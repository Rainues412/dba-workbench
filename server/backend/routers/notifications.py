"""Notification settings and outbox shared with the native desktop worker."""
import base64
import json
import time
import re
import urllib.error
import urllib.parse
import urllib.request

from fastapi import APIRouter, Header, HTTPException
from fastapi.responses import JSONResponse
from pydantic import BaseModel, ConfigDict, Field, StrictBool

from backend.concurrency import expected_revision
from backend.database import get_db_ctx
from backend.vault_backups import _dpapi

router = APIRouter()


class Changes(BaseModel):
    model_config = ConfigDict(extra="forbid")
    windows_enabled: StrictBool | None = None
    dingtalk_enabled: StrictBool | None = None
    notify_time: str | None = None
    client_id: str | None = Field(default=None, max_length=256)
    client_secret: str | None = Field(default=None, max_length=2048)
    robot_code: str | None = Field(default=None, max_length=256)
    user_id: str | None = Field(default=None, max_length=256)
    clear_secret: StrictBool | None = None
    test_delivery_id: int | None = Field(default=None, ge=1)


def _available(conn):
    row = conn.execute("SELECT heartbeat FROM notification_worker WHERE id=1").fetchone()
    return bool(row and row[0] >= int(time.time()) - 90)


def _settings(conn):
    result = dict(conn.execute("SELECT * FROM notification_settings WHERE id=1").fetchone())
    result.pop("id")
    result["secret_set"] = bool(result.pop("secret_dpapi"))
    encoded_phone = result.pop("phone_dpapi")
    try:
        result["phone"] = _decrypt_secret(encoded_phone).decode() if encoded_phone else ""
        result["phone_unavailable"] = False
    except (ValueError, OSError):
        result["phone"] = ""
        result["phone_unavailable"] = True
    result["windows_enabled"] = bool(result["windows_enabled"])
    result["dingtalk_enabled"] = bool(result["dingtalk_enabled"])
    result["worker_available"] = _available(conn)
    return result


@router.get("/settings")
def read_settings():
    with get_db_ctx() as conn:
        return _settings(conn)


def _apply_changes(saved, changes, require_config=True):
    if "notify_time" in changes:
        if not re.fullmatch(r"(?:[01]\d|2[0-3]):[0-5]\d", changes["notify_time"]):
            raise HTTPException(422, "请选择有效的通知时间。")
        saved["notify_time"] = changes["notify_time"]
    for key in ("client_id", "robot_code", "user_id"):
        if key in changes:
            value = changes[key].strip()
            if any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value):
                raise HTTPException(422, "钉钉标识格式不正确。")
            if key == "client_id" and value != saved[key] and saved["secret_dpapi"] and not changes.get("client_secret"):
                raise HTTPException(422, "更换 Client ID 时请同时填写新的 Client Secret。")
            saved[key] = value
    for key in ("windows_enabled", "dingtalk_enabled"):
        if key in changes:
            saved[key] = changes[key]
    if changes.get("clear_secret"):
        if saved["dingtalk_enabled"]:
            raise HTTPException(422, "请先关闭钉钉通知再清除密钥。")
        saved["secret_dpapi"] = ""
    if secret := changes.get("client_secret"):
        if any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in secret):
            raise HTTPException(422, "Client Secret 格式不正确。")
        try:
            saved["secret_dpapi"] = base64.urlsafe_b64encode(_dpapi(secret.encode(), True)).rstrip(b"=").decode()
        except OSError:
            raise HTTPException(503, "无法加密钉钉密钥，请在当前 Windows 账户下重试。") from None
    if require_config and saved["dingtalk_enabled"] and not all(saved[k] for k in ("client_id", "secret_dpapi", "robot_code", "user_id")):
        raise HTTPException(422, "请填写 Client ID、Client Secret、RobotCode 并绑定接收人。")


def _decrypt_secret(value):
    return _dpapi(base64.urlsafe_b64decode(value + "=" * (-len(value) % 4)), False)


@router.post("/settings/reveal-secret")
def reveal_secret(if_match: str | None = Header(None)):
    revision = expected_revision(if_match)
    with get_db_ctx() as conn:
        saved = dict(conn.execute("SELECT revision,secret_dpapi FROM notification_settings WHERE id=1").fetchone())
    if saved["revision"] != revision:
        raise HTTPException(409, "通知设置已更新，请重新读取。")
    if not saved["secret_dpapi"]:
        raise HTTPException(404, "尚未保存 Client Secret。")
    try:
        secret = _decrypt_secret(saved["secret_dpapi"]).decode()
    except (ValueError, OSError, UnicodeError):
        raise HTTPException(422, "Client Secret 无法解密，请重新填写。") from None
    return JSONResponse({"client_secret": secret}, headers={"Cache-Control": "no-store"})


@router.put("/settings")
def update_settings(body: Changes, if_match: str | None = Header(None)):
    revision = expected_revision(if_match)
    changes = body.model_dump(exclude_unset=True)
    if any(v is None for v in changes.values()):
        raise HTTPException(422, "设置值不能为空。")
    with get_db_ctx() as conn:
        saved = dict(conn.execute("SELECT * FROM notification_settings WHERE id=1").fetchone())
        if saved["revision"] != revision:
            raise HTTPException(409, "通知设置已更新，请重新读取。")
        requires_test = any(k in changes for k in ("client_id", "client_secret", "robot_code", "user_id"))
        tested = {}
        if requires_test:
            proof = conn.execute("""SELECT draft_config FROM notification_deliveries WHERE id=? AND draft_test=1
                AND state='sent' AND created_at>=datetime('now','-15 minutes')""", (changes.get("test_delivery_id"),)).fetchone()
            try:
                tested = json.loads(proof[0]) if proof and proof[0] else {}
            except ValueError:
                tested = {}
        if requires_test and "user_id" not in changes and tested.get("user_id"):
            changes["user_id"] = tested["user_id"]
        _apply_changes(saved, changes, require_config=requires_test)
        if requires_test:
            saved["phone_dpapi"] = tested.get("phone_dpapi", saved["phone_dpapi"])
        if requires_test:
            try:
                same_fields = all(saved[k] == tested.get(k) for k in ("client_id", "robot_code", "user_id"))
                same_secret = same_fields and _decrypt_secret(saved["secret_dpapi"]) == _decrypt_secret(tested["secret_dpapi"])
            except (ValueError, KeyError, OSError):
                same_secret = False
            if not same_secret:
                raise HTTPException(422, "请先测试当前钉钉配置，测试成功后再保存。")
        changed = conn.execute("""UPDATE notification_settings SET windows_enabled=:windows_enabled,
            dingtalk_enabled=:dingtalk_enabled,client_id=:client_id,secret_dpapi=:secret_dpapi,
            robot_code=:robot_code,user_id=:user_id,notify_time=:notify_time,phone_dpapi=:phone_dpapi,revision=revision+1 WHERE id=1 AND revision=:revision""", saved)
        if changed.rowcount != 1:
            raise HTTPException(409, "通知设置已更新，请重新读取。")
        if requires_test:
            conn.execute("UPDATE notification_deliveries SET draft_config='' WHERE id=?", (changes["test_delivery_id"],))
        conn.commit()
        return _settings(conn)


@router.get("/deliveries")
def deliveries():
    with get_db_ctx() as conn:
        return [dict(row) for row in conn.execute("""SELECT d.id,d.task_id,d.channel,d.state,d.attempts,d.draft_test,
            d.error,d.updated_at,COALESCE(t.title,'通知测试') AS title FROM notification_deliveries d
            LEFT JOIN tasks t ON t.id=d.task_id ORDER BY d.id DESC LIMIT 30""")]


@router.get("/deliveries/{delivery_id}")
def delivery(delivery_id: int):
    with get_db_ctx() as conn:
        row = conn.execute("""SELECT d.id,d.task_id,d.channel,d.state,d.attempts,d.draft_test,
            d.error,d.updated_at,COALESCE(t.title,'通知测试') AS title FROM notification_deliveries d
            LEFT JOIN tasks t ON t.id=d.task_id WHERE d.id=?""", (delivery_id,)).fetchone()
        if row is None:
            raise HTTPException(404, "通知记录不存在。")
        return dict(row)


class DraftConfiguration(BaseModel):
    model_config = ConfigDict(extra="forbid")
    client_id: str = Field(max_length=256)
    client_secret: str = Field(default="", max_length=2048)
    robot_code: str = Field(max_length=256)
    user_id: str = Field(max_length=256)


class TestMessage(BaseModel):
    model_config = ConfigDict(extra="forbid")
    channel: str
    configuration: DraftConfiguration | None = None


class BindingConfiguration(BaseModel):
    model_config = ConfigDict(extra="forbid")
    client_id: str = Field(max_length=256)
    client_secret: str = Field(default="", max_length=2048)
    robot_code: str = Field(max_length=256)
    phone: str = Field(max_length=32)


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def _dingtalk_post(url, payload, stage):
    request = urllib.request.Request(url, data=json.dumps(payload).encode(), headers={"Content-Type": "application/json"}, method="POST")
    try:
        with urllib.request.build_opener(_NoRedirect()).open(request, timeout=15) as response:
            value = json.loads(response.read(1024 * 1024))
            success = 200 <= response.status < 300
    except urllib.error.HTTPError as error:
        try:
            value = json.loads(error.read(1024 * 1024))
        except (ValueError, OSError):
            value = {}
        success = False
    except (OSError, ValueError):
        raise HTTPException(422, f"{stage}失败：无法连接钉钉或响应无效，请重试。") from None
    if not isinstance(value, dict):
        raise HTTPException(422, f"{stage}失败：钉钉响应无效，请重试。")
    if not success or value.get("errcode") not in (None, 0, "0") or (stage == "查询接收人" and value.get("errcode") not in (0, "0")):
        code = re.sub(r"[^a-zA-Z0-9._-]", "", str(value.get("code", value.get("errcode", "unknown"))))[:100]
        hint = "请核对 qyapi_get_member_by_mobile 权限、手机号及通讯录授权范围" if stage == "查询接收人" else "请核对 Client ID 和 Client Secret"
        raise HTTPException(422, f"{stage}失败（{code}），{hint}。")
    return value


def _lookup_user_id(candidate, phone):
    try:
        secret = _decrypt_secret(candidate["secret_dpapi"]).decode()
    except (OSError, ValueError):
        raise HTTPException(422, "无法解密钉钉密钥，请在当前 Windows 账户下重新填写。") from None
    token = _dingtalk_post("https://api.dingtalk.com/v1.0/oauth2/accessToken", {"appKey": candidate["client_id"], "appSecret": secret}, "获取访问令牌").get("accessToken")
    if not isinstance(token, str) or not token:
        raise HTTPException(422, "获取访问令牌失败，请核对 Client ID 和 Client Secret。")
    value = _dingtalk_post("https://oapi.dingtalk.com/topapi/v2/user/getbymobile?" + urllib.parse.urlencode({"access_token": token}), {"mobile": phone}, "查询接收人")
    result = value.get("result")
    user_id = result.get("userid") if isinstance(result, dict) else None
    if not isinstance(user_id, str) or not user_id.strip() or len(user_id) > 256 or any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in user_id):
        raise HTTPException(422, "查询接收人失败，请核对手机号、qyapi_get_member_by_mobile 权限及通讯录授权范围。")
    return user_id.strip()


def _queue_draft(conn, candidate):
    snapshot = {key: value for key, value in candidate.items() if key != "id"}
    snapshot["windows_enabled"] = bool(snapshot["windows_enabled"])
    snapshot["dingtalk_enabled"] = bool(snapshot["dingtalk_enabled"])
    cursor = conn.execute("INSERT INTO notification_deliveries(channel,draft_test,draft_config) VALUES('dingtalk',1,?)", (json.dumps(snapshot),))
    return {"id": cursor.lastrowid, "state": "pending"}


@router.post("/bind-test")
def bind_and_test(body: BindingConfiguration, if_match: str | None = Header(None)):
    revision = expected_revision(if_match)
    phone = body.phone.strip()
    if not re.fullmatch(r"\+?[0-9]{7,20}", phone):
        raise HTTPException(422, "请填写有效的接收手机号。")
    with get_db_ctx() as conn:
        if not _available(conn):
            raise HTTPException(503, "请启动原生桌面工作台并保持托盘运行。")
        candidate = dict(conn.execute("SELECT * FROM notification_settings WHERE id=1").fetchone())
        if candidate["revision"] != revision:
            raise HTTPException(409, "通知设置已更新，请核对后重试。")
        _apply_changes(candidate, {**body.model_dump(exclude={"phone"}), "dingtalk_enabled": True, "user_id": "pending-lookup"})
    # Phone and access token stay in this request only; no transaction is held over network I/O.
    candidate["user_id"] = _lookup_user_id(candidate, phone)
    try:
        candidate["phone_dpapi"] = base64.urlsafe_b64encode(_dpapi(phone.encode(), True)).rstrip(b"=").decode()
    except OSError:
        raise HTTPException(503, "无法加密绑定手机号，请在当前 Windows 账户下重试。") from None
    with get_db_ctx() as conn:
        if conn.execute("SELECT revision FROM notification_settings WHERE id=1").fetchone()[0] != revision:
            raise HTTPException(409, "通知设置已更新，请核对后重试。")
        if not _available(conn):
            raise HTTPException(503, "通知后台已停止，请启动工作台后重试。")
        queued = _queue_draft(conn, candidate)
        conn.commit()
        return queued


def _require_channel(conn, channel):
    if not _available(conn):
        raise HTTPException(503, "请启动原生桌面工作台并保持托盘运行。")
    settings = _settings(conn)
    if channel not in {"windows", "dingtalk"} or not settings[channel + "_enabled"] or (channel == "dingtalk" and not all(settings[key] for key in ("client_id", "secret_set", "robot_code", "user_id"))):
        raise HTTPException(422, "请先完成此通知渠道的配置并开启通知。")


@router.post("/test")
def test_message(body: TestMessage):
    with get_db_ctx() as conn:
        if body.configuration is not None:
            if not _available(conn):
                raise HTTPException(503, "请启动原生桌面工作台并保持托盘运行。")
            if body.channel != "dingtalk":
                raise HTTPException(422, "仅钉钉支持测试未保存的配置。")
            candidate = dict(conn.execute("SELECT * FROM notification_settings WHERE id=1").fetchone())
            _apply_changes(candidate, {**body.configuration.model_dump(), "dingtalk_enabled": True})
            queued = _queue_draft(conn, candidate)
            conn.commit()
            return queued
        else:
            _require_channel(conn, body.channel)
            cursor = conn.execute("INSERT INTO notification_deliveries(channel) VALUES(?)", (body.channel,))
        conn.commit()
        return {"id": cursor.lastrowid, "state": "pending"}


@router.post("/deliveries/{delivery_id}/retry")
def retry(delivery_id: int):
    with get_db_ctx() as conn:
        row = conn.execute("SELECT channel,draft_test FROM notification_deliveries WHERE id=?", (delivery_id,)).fetchone()
        if row is None:
            raise HTTPException(404, "通知记录不存在。")
        if row[1]:
            raise HTTPException(409, "请使用当前表单重新测试钉钉配置。")
        _require_channel(conn, row[0])
        changed = conn.execute("""UPDATE notification_deliveries SET state='pending',attempts=0,next_attempt=0,
            error='',updated_at=CURRENT_TIMESTAMP WHERE id=? AND state='failed' AND (task_id IS NULL OR (reminder_date=date('now','localtime') AND EXISTS(
            SELECT 1 FROM tasks t WHERE t.id=task_id AND t.notification_version=notification_deliveries.reminder_version
            AND t.status!='已完成' AND date(t.due_date)<=date('now','localtime','+1 day'))))""", (delivery_id,))
        if changed.rowcount != 1:
            raise HTTPException(409, "该提醒已取消或当前无需重试。")
        conn.commit()
        return {"id": delivery_id, "state": "pending"}
