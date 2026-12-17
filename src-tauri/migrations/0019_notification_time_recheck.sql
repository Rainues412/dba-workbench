-- A saved time change rechecks today's eligible tasks in the same transaction.
ALTER TABLE notification_deliveries ADD COLUMN immediate INTEGER NOT NULL DEFAULT 0;
CREATE TRIGGER notification_time_recheck AFTER UPDATE OF notify_time ON notification_settings
WHEN OLD.notify_time != NEW.notify_time
BEGIN
    INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel,immediate)
    SELECT id,notification_version,date('now','localtime'),'windows',1 FROM tasks
    WHERE NEW.windows_enabled=1 AND status!='已完成' AND date(due_date)<=date('now','localtime','+1 day');
    INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel,immediate)
    SELECT id,notification_version,date('now','localtime'),'dingtalk',1 FROM tasks
    WHERE NEW.dingtalk_enabled=1 AND status!='已完成' AND date(due_date)<=date('now','localtime','+1 day');
    UPDATE notification_deliveries SET immediate=1,state='pending',attempts=0,next_attempt=0,error=''
    WHERE reminder_date=date('now','localtime') AND state IN ('pending','failed')
    AND task_id IS NOT NULL AND EXISTS(SELECT 1 FROM tasks t WHERE t.id=task_id
        AND t.notification_version=notification_deliveries.reminder_version AND t.status!='已完成'
        AND date(t.due_date)<=date('now','localtime','+1 day'));
END;
