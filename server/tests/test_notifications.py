"""HTTP configuration/outbox contract; delivery belongs to the native host."""
import base64
import json
import sqlite3
import time

from backend.vault_backups import _dpapi


def save(client, changes, revision=1):
    return client.put("/api/notifications/settings", json=changes, headers={"If-Match": str(revision)})


def simulate_accepted_draft(client, path, configuration):
    # HTTP only enqueues. Simulate the native worker accepting the test here;
    # native tests exercise the real queue transition and sender contract.
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_worker VALUES(1,?) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat", (int(time.time()),))
    queued = client.post("/api/notifications/test", json={"channel": "dingtalk", "configuration": configuration})
    assert queued.status_code == 200, queued.text
    delivery_id = queued.json()["id"]
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE id=?", (delivery_id,))
    return delivery_id


def test_notification_secret_is_encrypted_and_never_returned(client, isolated_app):
    _, path = isolated_app
    initial = client.get("/api/notifications/settings").json()
    assert not initial["windows_enabled"] and not initial["secret_set"]
    configuration = {"client_id": "test-client", "client_secret": "isolated-notification-secret", "robot_code": "test-robot", "user_id": "self-user"}
    proof = simulate_accepted_draft(client, path, configuration)
    response = save(client, {"windows_enabled": True, "dingtalk_enabled": True, **configuration, "test_delivery_id": proof})
    assert response.status_code == 200, response.text
    assert response.json()["secret_set"] and "isolated-notification-secret" not in response.text
    assert "secret_dpapi" not in response.json() and "client_secret" not in response.json()
    with sqlite3.connect(path) as conn:
        encoded = conn.execute("SELECT secret_dpapi FROM notification_settings").fetchone()[0]
        assert _dpapi(base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)), False) == b"isolated-notification-secret"
    assert save(client, {"windows_enabled": False}).status_code == 409
    assert save(client, {"client_id": "changed"}, 2).status_code == 422
    assert save(client, {"clear_secret": True}, 2).status_code == 422
    assert save(client, {"dingtalk_enabled": False, "clear_secret": True}, 2).json()["secret_set"] is False


def test_notification_secret_reveal_is_explicit_revision_checked_and_not_cached(client, isolated_app):
    _, path = isolated_app
    endpoint = "/api/notifications/settings/reveal-secret"
    assert client.post(endpoint).status_code == 428
    assert client.post(endpoint, headers={"If-Match": "1"}).status_code == 404
    configuration = {"client_id": "test-client", "client_secret": "reveal-only-secret", "robot_code": "test-robot", "user_id": "self-user"}
    proof = simulate_accepted_draft(client, path, configuration)
    assert save(client, {**configuration, "test_delivery_id": proof}).status_code == 200
    assert "reveal-only-secret" not in client.get("/api/notifications/settings").text
    assert client.get(endpoint).status_code == 405
    assert client.post(endpoint, headers={"If-Match": "1"}).status_code == 409
    assert client.post(endpoint, headers={"If-Match": "2", "X-CSRF-Token": "wrong"}).status_code == 403
    response = client.post(endpoint, headers={"If-Match": "2"})
    assert response.status_code == 200 and response.json() == {"client_secret": "reveal-only-secret"}
    assert response.headers["Cache-Control"] == "no-store"
    assert client.get("/api/notifications/settings").json()["revision"] == 2
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_settings SET secret_dpapi='invalid-ciphertext'")
    failed = client.post(endpoint, headers={"If-Match": "2"})
    assert failed.status_code == 422 and "invalid-ciphertext" not in failed.text


def test_notification_validation_and_csrf(client):
    assert save(client, {"dingtalk_enabled": True, "client_id": ""}).status_code == 422
    assert save(client, {"windows_enabled": None}).status_code == 422
    assert save(client, {"windows_enabled": "true"}).status_code == 422
    assert save(client, {"notify_time": "25:00"}).status_code == 422
    assert save(client, {"robot_code": "a\nb"}).status_code == 422
    assert client.put("/api/notifications/settings", json={"windows_enabled": True}).status_code == 428
    assert client.post("/api/notifications/test", json={"channel": "windows"}, headers={"X-CSRF-Token": "wrong"}).status_code == 403
    assert save(client, {"notify_time": "10:15"}).json()["notify_time"] == "10:15"


def test_time_change_requeues_eligible_sent_jobs_immediately(client, isolated_app):
    _, path = isolated_app
    save(client, {"windows_enabled": True})
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('today',date('now','localtime'),'待处理')")
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('tomorrow',date('now','localtime','+1 day'),'待处理')")
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('overdue',date('now','localtime','-2 days'),'待处理')")
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('completed',date('now','localtime'),'已完成')")
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('future',date('now','localtime','+2 days'),'待处理')")
    assert save(client, {"notify_time": "23:59"}, 2).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT count(*) FROM notification_deliveries WHERE immediate=1").fetchone()[0] == 3
        conn.execute("UPDATE notification_deliveries SET state='sent'")
    assert save(client, {"notify_time": "23:58"}, 3).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT count(*) FROM notification_deliveries").fetchone()[0] == 3
        assert conn.execute("SELECT count(*) FROM notification_deliveries WHERE state='pending' AND immediate=1 AND attempts=0").fetchone()[0] == 3


def test_notification_upgrade_keeps_existing_tasks_and_rollback_database(tmp_path, monkeypatch):
    import backend.migrations as migrations
    path = tmp_path / "old-workspace.db"
    files = migrations._migration_files()
    with monkeypatch.context() as patch:
        patch.setattr(migrations, "_migration_files", lambda: files[:17])
        migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO users(username,password_hash) VALUES('local-owner','!')")
        conn.execute("INSERT INTO tasks(title,due_date,description) VALUES('保留任务','2026-12-04','原有说明')")
    migrations.migrate(path)
    migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT title,due_date,description FROM tasks").fetchone() == ("保留任务", "2026-12-04", "原有说明")
        assert conn.execute("SELECT notify_time FROM notification_settings").fetchone()[0] == "09:30"
        assert conn.execute("PRAGMA foreign_key_check").fetchall() == []
    with sqlite3.connect(path.with_name("old-workspace.before-task-notifications.db")) as backup:
        assert backup.execute("PRAGMA user_version").fetchone()[0] == 17
        assert backup.execute("SELECT title FROM tasks").fetchone()[0] == "保留任务"
        assert backup.execute("SELECT count(*) FROM sqlite_master WHERE name='notification_settings'").fetchone()[0] == 0


def test_notification_test_and_retry_require_worker_and_actual_state(client, isolated_app):
    _, path = isolated_app
    save(client, {"windows_enabled": True})
    assert client.post("/api/notifications/test", json={"channel": "windows"}).status_code == 503
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_worker VALUES(1,?)", (int(time.time()),))
    queued = client.post("/api/notifications/test", json={"channel": "windows"})
    assert queued.status_code == 200 and queued.json()["state"] == "pending"
    delivery_id = queued.json()["id"]
    assert client.post("/api/notifications/test", json={"channel": "invalid"}).status_code == 422
    assert client.post(f"/api/notifications/deliveries/{delivery_id}/retry").status_code == 409
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_deliveries SET state='failed',attempts=3,error='模拟失败' WHERE id=?", (delivery_id,))
    assert client.get("/api/notifications/deliveries").json()[0]["error"] == "模拟失败"
    assert client.post(f"/api/notifications/deliveries/{delivery_id}/retry").json()["state"] == "pending"


def test_task_completion_and_reschedule_cancel_queued_deliveries(client, isolated_app):
    _, path = isolated_app
    task = client.post("/api/tasks/", json={"title": "待通知任务", "due_date": "2026-12-04"}).json()
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_deliveries(task_id,reminder_version,channel) VALUES(?,1,'windows')", (task["id"],))
    updated = client.put(f"/api/tasks/{task['id']}", json={"due_date": "2026-12-05"}, headers={"If-Match": str(task["revision"])}).json()
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT state FROM notification_deliveries").fetchone()[0] == "skipped"
        assert conn.execute("SELECT notification_version FROM tasks WHERE id=?", (task["id"],)).fetchone()[0] == 2
        conn.execute("INSERT INTO notification_deliveries(task_id,reminder_version,channel) VALUES(?,2,'windows')", (task["id"],))
    assert client.put(f"/api/tasks/{task['id']}", json={"status": "已完成"}, headers={"If-Match": str(updated["revision"])}).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT COUNT(*) FROM notification_deliveries WHERE state!='skipped'").fetchone()[0] == 0


def test_time_recheck_upgrade_preserves_saved_settings_and_schema18_backup(tmp_path, monkeypatch):
    import backend.migrations as migrations
    path = tmp_path / "configured-workspace.db"
    files = migrations._migration_files()
    with monkeypatch.context() as patch:
        patch.setattr(migrations, "_migration_files", lambda: files[:18])
        migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO users(username,password_hash) VALUES('local-owner','!')")
        conn.execute("INSERT INTO tasks(title,due_date,description) VALUES('保留任务','2026-12-04','原有说明')")
        conn.execute("UPDATE notification_settings SET windows_enabled=1,notify_time='10:15',revision=4")
        conn.execute("INSERT INTO notification_deliveries(task_id,reminder_version,reminder_date,channel,state) VALUES(1,1,'2026-12-04','windows','sent')")
    migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT windows_enabled,notify_time,revision FROM notification_settings").fetchone() == (1, "10:15", 4)
        assert conn.execute("SELECT title,description FROM tasks").fetchone() == ("保留任务", "原有说明")
        assert conn.execute("SELECT state,immediate FROM notification_deliveries").fetchone() == ("sent", 0)
        assert conn.execute("PRAGMA foreign_key_check").fetchall() == []
    with sqlite3.connect(path.with_name("configured-workspace.before-notification-recheck.db")) as backup:
        assert backup.execute("PRAGMA user_version").fetchone()[0] == 18
        assert backup.execute("SELECT notify_time,revision FROM notification_settings").fetchone() == ("10:15", 4)
        assert "immediate" not in [row[1] for row in backup.execute("PRAGMA table_info(notification_deliveries)")]
    with sqlite3.connect(path.with_name("configured-workspace.before-notification-draft-tests.db")) as backup:
        assert backup.execute("PRAGMA user_version").fetchone()[0] == 19
        assert backup.execute("SELECT notify_time,revision FROM notification_settings").fetchone() == ("10:15", 4)
        assert "draft_config" not in [row[1] for row in backup.execute("PRAGMA table_info(notification_deliveries)")]


def test_dingtalk_draft_is_tested_before_enable_or_save_without_exposing_secret(client, isolated_app):
    _, path = isolated_app
    configuration = {"client_id": "draft-client", "client_secret": "draft-only-secret", "robot_code": "draft-robot", "user_id": "draft-user"}
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_worker VALUES(1,?)", (int(time.time()),))
    before = client.get("/api/notifications/settings").json()
    assert save(client, {**configuration, "dingtalk_enabled": True}).status_code == 422
    queued = client.post("/api/notifications/test", json={"channel": "dingtalk", "configuration": configuration})
    assert queued.status_code == 200, queued.text
    delivery_id = queued.json()["id"]
    assert client.get("/api/notifications/settings").json() == before
    for url in ("/api/notifications/deliveries", f"/api/notifications/deliveries/{delivery_id}"):
        response = client.get(url)
        assert response.status_code == 200
        assert "draft-only-secret" not in response.text and "draft_config" not in response.text and "secret_dpapi" not in response.text
    with sqlite3.connect(path) as conn:
        snapshot = conn.execute("SELECT draft_config FROM notification_deliveries WHERE id=?", (delivery_id,)).fetchone()[0]
        assert "draft-only-secret" not in snapshot
        candidate = json.loads(snapshot)
        assert candidate["windows_enabled"] is False and candidate["dingtalk_enabled"] is True
        encoded = candidate["secret_dpapi"]
        assert _dpapi(base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)), False) == b"draft-only-secret"
    body = {**configuration, "dingtalk_enabled": True, "test_delivery_id": delivery_id}
    assert save(client, body).status_code == 422  # Queued is not success.
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE id=?", (delivery_id,))
    assert save(client, {**body, "user_id": "different-user"}).status_code == 422
    assert save(client, body).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT draft_config FROM notification_deliveries WHERE id=?", (delivery_id,)).fetchone()[0] == ""
    assert save(client, body, 2).status_code == 422  # Receipts are consumed.
    assert client.post(f"/api/notifications/deliveries/{delivery_id}/retry").status_code == 409
    assert client.get("/api/notifications/deliveries/99999").status_code == 404


def test_dingtalk_test_receipt_rejects_expired_or_changed_secret(client, isolated_app):
    _, path = isolated_app
    configuration = {"client_id": "draft-client", "client_secret": "draft-secret", "robot_code": "draft-robot", "user_id": "draft-user"}
    delivery_id = simulate_accepted_draft(client, path, configuration)
    body = {**configuration, "dingtalk_enabled": True, "test_delivery_id": delivery_id}
    assert save(client, {**body, "client_secret": "other-secret"}).status_code == 422
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_deliveries SET created_at=datetime('now','-16 minutes') WHERE id=?", (delivery_id,))
    assert save(client, body).status_code == 422
    assert client.get("/api/notifications/settings").json()["revision"] == 1


def test_phone_binding_saves_resolved_user_and_encrypted_phone_after_success(client, isolated_app, monkeypatch):
    from backend.routers import notifications
    _, path = isolated_app
    phone = "13800000000"
    calls = []
    def post(url, payload, stage):
        calls.append((url, payload, stage))
        if stage == "获取访问令牌":
            assert payload == {"appKey": "phone-client", "appSecret": "phone-secret"}
            return {"accessToken": "lookup-token", "expireIn": 7200}
        assert url == "https://oapi.dingtalk.com/topapi/v2/user/getbymobile?access_token=lookup-token"
        assert payload == {"mobile": phone}
        # A second writer can commit during lookup: the settings transaction has ended.
        with sqlite3.connect(path, timeout=.2) as other:
            other.execute("INSERT INTO notification_worker VALUES(1,?) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat", (int(time.time()),))
        return {"errcode": 0, "result": {"userid": "resolved-user"}}
    monkeypatch.setattr(notifications, "_dingtalk_post", post)
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_worker VALUES(1,?)", (int(time.time()),))
    config = {"client_id": "phone-client", "client_secret": "phone-secret", "robot_code": "phone-robot"}
    response = client.post("/api/notifications/bind-test", json={**config, "phone": phone}, headers={"If-Match": "1"})
    assert response.status_code == 200, response.text
    delivery_id = response.json()["id"]
    assert len(calls) == 2
    assert client.get("/api/notifications/settings").json()["user_id"] == ""
    assert save(client, {**config, "dingtalk_enabled": True, "test_delivery_id": delivery_id}).status_code == 422
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE id=?", (delivery_id,))
        assert phone not in "\n".join(conn.iterdump())
    response = save(client, {**config, "dingtalk_enabled": True, "test_delivery_id": delivery_id})
    assert response.status_code == 200, response.text
    assert response.json()["user_id"] == "resolved-user" and response.json()["dingtalk_enabled"]
    assert response.json()["phone"] == phone and "phone-secret" not in response.text
    assert "phone_dpapi" not in response.json()
    assert client.get("/api/notifications/settings").json()["phone"] == phone
    with sqlite3.connect(path) as conn:
        assert phone not in "\n".join(conn.iterdump())
        encoded = conn.execute("SELECT phone_dpapi FROM notification_settings").fetchone()[0]
        assert _dpapi(base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)), False).decode() == phone
    assert client.post("/api/notifications/test", json={"channel": "dingtalk"}).status_code == 200
    assert len(calls) == 2  # Saved recipient tests and scheduled sends do not look up the phone again.


def test_replacement_phone_lookup_failure_preserves_saved_binding_and_reports_lookup_permission(client, isolated_app, monkeypatch):
    from backend.routers import notifications
    from fastapi import HTTPException
    _, path = isolated_app
    config = {"client_id": "saved-client", "client_secret": "saved-secret", "robot_code": "saved-robot", "user_id": "saved-user"}
    receipt = simulate_accepted_draft(client, path, config)
    assert save(client, {**config, "dingtalk_enabled": True, "test_delivery_id": receipt}).status_code == 200
    before = client.get("/api/notifications/settings").json()
    def fail(candidate, phone):
        raise HTTPException(422, "查询接收人失败，请核对 qyapi_get_member_by_mobile 权限及通讯录授权范围。")
    monkeypatch.setattr(notifications, "_lookup_user_id", fail)
    response = client.post("/api/notifications/bind-test", json={"client_id": "saved-client", "robot_code": "saved-robot", "phone": "13800000000"}, headers={"If-Match": "2"})
    assert response.status_code == 422 and "qyapi_get_member_by_mobile" in response.text
    assert "13800000000" not in response.text
    assert client.get("/api/notifications/settings").json() == before


def test_binding_rejects_concurrent_setting_change_and_sanitizes_remote_error(client, isolated_app, monkeypatch):
    from backend.routers import notifications
    _, path = isolated_app
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO notification_worker VALUES(1,?)", (int(time.time()),))
    def lookup(candidate, phone):
        with sqlite3.connect(path) as conn:
            conn.execute("UPDATE notification_settings SET revision=revision+1")
        return "stale-result"
    monkeypatch.setattr(notifications, "_lookup_user_id", lookup)
    body = {"client_id": "phone-client", "client_secret": "phone-secret", "robot_code": "phone-robot", "phone": "13800000000"}
    assert client.post("/api/notifications/bind-test", json=body, headers={"If-Match": "1"}).status_code == 409
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT count(*) FROM notification_deliveries").fetchone()[0] == 0
    class Response:
        status = 200
        def __enter__(self): return self
        def __exit__(self, *args): pass
        def read(self, limit): return json.dumps({"errcode": 60011, "errmsg": "echo 13800000000 phone-secret lookup-token"}).encode()
    class Opener:
        def open(self, request, timeout): return Response()
    monkeypatch.setattr(notifications.urllib.request, "build_opener", lambda *args: Opener())
    import pytest
    with pytest.raises(notifications.HTTPException) as error:
        notifications._dingtalk_post("https://oapi.dingtalk.com/example", {}, "查询接收人")
    detail = error.value.detail
    assert "qyapi_get_member_by_mobile" in detail and "60011" in detail
    assert all(value not in detail for value in ("13800000000", "phone-secret", "lookup-token"))


def test_phone_display_upgrade_keeps_old_binding_and_creates_schema20_backup(tmp_path, monkeypatch):
    import backend.migrations as migrations
    path = tmp_path / "before-phone-display.db"
    files = migrations._migration_files()
    with monkeypatch.context() as patch:
        patch.setattr(migrations, "_migration_files", lambda: files[:20])
        migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO users(username,password_hash) VALUES('local-owner','!')")
        conn.execute("UPDATE notification_settings SET user_id='saved-user',revision=7")
    migrations.migrate(path)
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT user_id,revision,phone_dpapi FROM notification_settings").fetchone() == ("saved-user", 7, "")
    with sqlite3.connect(path.with_name("before-phone-display.before-notification-phone-display.db")) as conn:
        assert conn.execute("PRAGMA user_version").fetchone()[0] == 20
        assert conn.execute("SELECT user_id,revision FROM notification_settings").fetchone() == ("saved-user", 7)
        assert "phone_dpapi" not in [row[1] for row in conn.execute("PRAGMA table_info(notification_settings)")]


def test_unreadable_phone_does_not_block_other_notification_settings(client, isolated_app):
    _, path = isolated_app
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE notification_settings SET phone_dpapi='invalid-encrypted-phone'")
    settings = client.get("/api/notifications/settings")
    assert settings.status_code == 200
    assert settings.json()["phone"] == "" and settings.json()["phone_unavailable"]
    assert "phone_dpapi" not in settings.json() and "invalid-encrypted-phone" not in settings.text


def test_reenabled_channels_resend_only_their_own_eligible_tasks(client, isolated_app):
    _, path = isolated_app
    config = {"client_id": "test-client", "client_secret": "test-secret", "robot_code": "test-robot", "user_id": "self-user"}
    receipt = simulate_accepted_draft(client, path, config)
    assert save(client, {**config, "windows_enabled": True, "dingtalk_enabled": True, "notify_time": "23:59", "test_delivery_id": receipt}).status_code == 200
    with sqlite3.connect(path) as conn:
        task_id = conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('eligible',date('now','localtime'),'待处理')").lastrowid
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('complete',date('now','localtime'),'已完成')")
        conn.execute("INSERT INTO tasks(title,due_date,status) VALUES('future',date('now','localtime','+2 days'),'待处理')")
        for channel in ("windows", "dingtalk"):
            conn.execute("INSERT INTO notification_deliveries(task_id,reminder_version,channel,state,attempts) VALUES(?,1,?,'sent',1)", (task_id, channel))
    assert save(client, {"windows_enabled": False}, 2).status_code == 200
    assert save(client, {"windows_enabled": True}, 3).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT channel,state,immediate FROM notification_deliveries WHERE task_id IS NOT NULL ORDER BY channel").fetchall() == [("dingtalk", "sent", 0), ("windows", "pending", 1)]
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE task_id IS NOT NULL")
    assert save(client, {"dingtalk_enabled": False}, 4).status_code == 200
    # A tested saved configuration can be re-enabled without another test or phone lookup.
    assert save(client, {"dingtalk_enabled": True}, 5).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT channel,state FROM notification_deliveries WHERE task_id IS NOT NULL ORDER BY channel").fetchall() == [("dingtalk", "pending"), ("windows", "sent")]
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE task_id IS NOT NULL")
    assert save(client, {"notify_time": "23:58"}, 6).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT count(*) FROM notification_deliveries WHERE task_id IS NOT NULL AND state='pending' AND immediate=1").fetchone()[0] == 2
        conn.execute("UPDATE notification_deliveries SET state='sent' WHERE task_id IS NOT NULL")
    assert save(client, {"windows_enabled": False}, 7).status_code == 200
    assert save(client, {"notify_time": "23:57"}, 8).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT channel,state FROM notification_deliveries WHERE task_id IS NOT NULL ORDER BY channel").fetchall() == [("dingtalk", "pending"), ("windows", "sent")]


def test_saving_changed_dingtalk_config_resends_dingtalk_and_keeps_windows_sent(client, isolated_app):
    _, path = isolated_app
    config = {"client_id": "test-client", "client_secret": "test-secret", "robot_code": "test-robot", "user_id": "self-user"}
    receipt = simulate_accepted_draft(client, path, config)
    assert save(client, {**config, "windows_enabled": True, "dingtalk_enabled": True, "notify_time": "23:59", "test_delivery_id": receipt}).status_code == 200
    with sqlite3.connect(path) as conn:
        task_id = conn.execute("INSERT INTO tasks(title,due_date) VALUES('due',date('now','localtime'))").lastrowid
        for channel in ("windows", "dingtalk"):
            conn.execute("INSERT INTO notification_deliveries(task_id,reminder_version,channel,state,attempts) VALUES(?,1,?,'sent',1)", (task_id, channel))
    changed = {**config, "robot_code": "replacement-robot"}
    receipt = simulate_accepted_draft(client, path, changed)
    assert save(client, {**changed, "dingtalk_enabled": True, "test_delivery_id": receipt}, 2).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT channel,state FROM notification_deliveries WHERE task_id IS NOT NULL ORDER BY channel").fetchall() == [("dingtalk", "pending"), ("windows", "sent")]


def test_enabling_channel_before_daily_time_enqueues_eligible_tasks(client, isolated_app):
    _, path = isolated_app
    assert save(client, {"notify_time": "23:59"}).status_code == 200
    with sqlite3.connect(path) as conn:
        conn.execute("INSERT INTO tasks(title,due_date) VALUES('due',date('now','localtime'))")
    assert save(client, {"windows_enabled": True}, 2).status_code == 200
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT channel,state,immediate FROM notification_deliveries").fetchall() == [("windows", "pending", 1)]


def test_switch_preferences_save_independently_before_dingtalk_configuration(client, isolated_app):
    _, path = isolated_app
    response = save(client, {"dingtalk_enabled": True})
    assert response.status_code == 200 and response.json()["dingtalk_enabled"]
    assert not response.json()["secret_set"] and not response.json()["user_id"]
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT dingtalk_enabled FROM notification_settings").fetchone()[0] == 1
        conn.execute("INSERT INTO notification_worker VALUES(1,?)", (int(time.time()),))
    assert client.post("/api/notifications/test", json={"channel": "dingtalk"}).status_code == 422
    response = save(client, {"windows_enabled": True}, 2)
    assert response.status_code == 200 and response.json()["windows_enabled"] and response.json()["dingtalk_enabled"]
    assert save(client, {"dingtalk_enabled": False}, 3).status_code == 200
