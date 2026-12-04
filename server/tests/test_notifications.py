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


def test_notification_validation_and_csrf(client):
    assert save(client, {"dingtalk_enabled": True}).status_code == 422
    assert save(client, {"windows_enabled": None}).status_code == 422
    assert save(client, {"windows_enabled": "true"}).status_code == 422
    assert save(client, {"notify_time": "25:00"}).status_code == 422
    assert save(client, {"robot_code": "a\nb"}).status_code == 422
    assert client.put("/api/notifications/settings", json={"windows_enabled": True}).status_code == 428
    assert client.post("/api/notifications/test", json={"channel": "windows"}, headers={"X-CSRF-Token": "wrong"}).status_code == 403
    assert save(client, {"notify_time": "10:15"}).json()["notify_time"] == "10:15"


def test_time_change_enqueues_immediate_reminders_without_repeating_sent_jobs(client, isolated_app):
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
        assert conn.execute("SELECT count(*) FROM notification_deliveries WHERE state='sent'").fetchone()[0] == 3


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
