"""Notification settings and outbox shared with the native desktop worker."""
import base64
import json
import time
import re

from fastapi import APIRouter, Header, HTTPException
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
    result["windows_enabled"] = bool(result["windows_enabled"])
    result["dingtalk_enabled"] = bool(result["dingtalk_enabled"])
    result["worker_available"] = _available(conn)
    return result


@router.get("/settings")
def read_settings():
    with get_db_ctx() as conn:
        return _settings(conn)


def _apply_changes(saved, changes):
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
        saved["secret_dpapi"] = ""
    if secret := changes.get("client_secret"):
        if any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in secret):
            raise HTTPException(422, "Client Secret 格式不正确。")
        try:
            saved["secret_dpapi"] = base64.urlsafe_b64encode(_dpapi(secret.encode(), True)).rstrip(b"=").decode()
        except OSError:
            raise HTTPException(503, "无法加密钉钉密钥，请在当前 Windows 账户下重试。") from None
    if saved["dingtalk_enabled"] and not all(saved[k] for k in ("client_id", "secret_dpapi", "robot_code", "user_id")):
        raise HTTPException(422, "请填写 Client ID、Client Secret、RobotCode 和接收人的 UserID。")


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
        _apply_changes(saved, changes)
        requires_test = changes.get("dingtalk_enabled") is True or any(k in changes for k in ("client_id", "client_secret", "robot_code", "user_id"))
        if requires_test:
            proof = conn.execute("""SELECT draft_config FROM notification_deliveries WHERE id=? AND draft_test=1
                AND state='sent' AND created_at>=datetime('now','-15 minutes')""", (changes.get("test_delivery_id"),)).fetchone()
            try:
                tested = json.loads(proof[0]) if proof and proof[0] else {}
                same_fields = all(saved[k] == tested.get(k) for k in ("client_id", "robot_code", "user_id"))
                def decrypt_secret(value):
                    return _dpapi(base64.urlsafe_b64decode(value + "=" * (-len(value) % 4)), False)
                same_secret = same_fields and decrypt_secret(saved["secret_dpapi"]) == decrypt_secret(tested["secret_dpapi"])
            except (ValueError, KeyError, OSError):
                same_secret = False
            if not same_secret:
                raise HTTPException(422, "请先测试当前钉钉配置，测试成功后再保存。")
        changed = conn.execute("""UPDATE notification_settings SET windows_enabled=:windows_enabled,
            dingtalk_enabled=:dingtalk_enabled,client_id=:client_id,secret_dpapi=:secret_dpapi,
            robot_code=:robot_code,user_id=:user_id,notify_time=:notify_time,revision=revision+1 WHERE id=1 AND revision=:revision""", saved)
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


def _require_channel(conn, channel):
    if not _available(conn):
        raise HTTPException(503, "请启动原生桌面工作台并保持托盘运行。")
    if channel not in {"windows", "dingtalk"} or not _settings(conn)[channel + "_enabled"]:
        raise HTTPException(422, "请先保存并启用此通知渠道。")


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
            candidate.pop("id")
            candidate["windows_enabled"] = bool(candidate["windows_enabled"])
            candidate["dingtalk_enabled"] = bool(candidate["dingtalk_enabled"])
            cursor = conn.execute("INSERT INTO notification_deliveries(channel,draft_test,draft_config) VALUES('dingtalk',1,?)", (json.dumps(candidate),))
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
