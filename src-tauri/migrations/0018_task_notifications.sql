-- Additive migration: existing deadlines, task data and vaults remain intact.
ALTER TABLE tasks ADD COLUMN notification_version INTEGER NOT NULL DEFAULT 1;

CREATE TABLE notification_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    windows_enabled INTEGER NOT NULL DEFAULT 0 CHECK (windows_enabled IN (0, 1)),
    dingtalk_enabled INTEGER NOT NULL DEFAULT 0 CHECK (dingtalk_enabled IN (0, 1)),
    notify_time TEXT NOT NULL DEFAULT '09:30',
    client_id TEXT NOT NULL DEFAULT '',
    secret_dpapi TEXT NOT NULL DEFAULT '',
    robot_code TEXT NOT NULL DEFAULT '',
    user_id TEXT NOT NULL DEFAULT '',
    revision INTEGER NOT NULL DEFAULT 1
);
INSERT INTO notification_settings(id) VALUES(1);

CREATE TABLE notification_worker (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    heartbeat INTEGER NOT NULL
);
CREATE TABLE notification_deliveries (
    id INTEGER PRIMARY KEY,
    task_id INTEGER REFERENCES tasks(id) ON DELETE CASCADE,
    reminder_version INTEGER NOT NULL DEFAULT 0,
    reminder_date TEXT NOT NULL DEFAULT (date('now', 'localtime')),
    channel TEXT NOT NULL CHECK (channel IN ('windows', 'dingtalk')),
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'sending', 'sent', 'failed', 'skipped')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt INTEGER NOT NULL DEFAULT 0,
    claimed_at INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(task_id, reminder_version, reminder_date, channel)
);
CREATE INDEX notification_due ON notification_deliveries(state, next_attempt);
CREATE TRIGGER task_reminder_changed AFTER UPDATE OF due_date, status ON tasks
WHEN OLD.due_date IS NOT NEW.due_date OR (OLD.status = '已完成' AND NEW.status != '已完成')
BEGIN
    UPDATE tasks SET notification_version = notification_version + 1 WHERE id = NEW.id;
    UPDATE notification_deliveries SET state = 'skipped', error = '', updated_at = CURRENT_TIMESTAMP
    WHERE task_id = NEW.id AND state IN ('pending', 'sending', 'failed');
END;
CREATE TRIGGER task_reminder_completed AFTER UPDATE OF status ON tasks
WHEN NEW.status = '已完成'
BEGIN
    UPDATE notification_deliveries SET state = 'skipped', error = '', updated_at = CURRENT_TIMESTAMP
    WHERE task_id = NEW.id AND state IN ('pending', 'sending', 'failed');
END;
