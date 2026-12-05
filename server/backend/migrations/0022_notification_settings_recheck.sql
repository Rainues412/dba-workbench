-- Every effective configuration change rechecks today's eligible tasks.
-- Sent reminders are requeued only for the channel being re-enabled/reconfigured,
-- or for all enabled channels when the daily reminder time changes.
DROP TRIGGER notification_time_recheck;
CREATE TRIGGER notification_settings_recheck AFTER UPDATE ON notification_settings
WHEN OLD.windows_enabled IS NOT NEW.windows_enabled OR OLD.dingtalk_enabled IS NOT NEW.dingtalk_enabled
    OR OLD.notify_time IS NOT NEW.notify_time OR OLD.client_id IS NOT NEW.client_id
    OR OLD.secret_dpapi IS NOT NEW.secret_dpapi OR OLD.robot_code IS NOT NEW.robot_code
    OR OLD.user_id IS NOT NEW.user_id OR OLD.phone_dpapi IS NOT NEW.phone_dpapi
BEGIN
    INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel,immediate)
    SELECT id,notification_version,date('now','localtime'),'windows',1 FROM tasks
    WHERE NEW.windows_enabled=1 AND status!='已完成' AND date(due_date)<=date('now','localtime','+1 day');
    INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel,immediate)
    SELECT id,notification_version,date('now','localtime'),'dingtalk',1 FROM tasks
    WHERE NEW.dingtalk_enabled=1 AND status!='已完成' AND date(due_date)<=date('now','localtime','+1 day');
    UPDATE notification_deliveries SET immediate=1,state='pending',attempts=0,next_attempt=0,error='',updated_at=CURRENT_TIMESTAMP
    WHERE reminder_date=date('now','localtime') AND task_id IS NOT NULL
    AND ((channel='windows' AND NEW.windows_enabled=1) OR (channel='dingtalk' AND NEW.dingtalk_enabled=1))
    AND (state IN ('pending','failed') OR (state='sent' AND (
        OLD.notify_time IS NOT NEW.notify_time
        OR (channel='windows' AND OLD.windows_enabled=0 AND NEW.windows_enabled=1)
        OR (channel='dingtalk' AND (OLD.dingtalk_enabled=0 AND NEW.dingtalk_enabled=1
            OR OLD.client_id IS NOT NEW.client_id OR OLD.secret_dpapi IS NOT NEW.secret_dpapi
            OR OLD.robot_code IS NOT NEW.robot_code OR OLD.user_id IS NOT NEW.user_id
            OR OLD.phone_dpapi IS NOT NEW.phone_dpapi)))))
    AND EXISTS(SELECT 1 FROM tasks t WHERE t.id=task_id
        AND t.notification_version=notification_deliveries.reminder_version AND t.status!='已完成'
        AND date(t.due_date)<=date('now','localtime','+1 day'));
END;
