//! One native worker owns delivery in both desktop and browser mode.
//! HTTP and IPC enqueue tests; no network request holds a UI/runtime mutex or DB transaction.
use crate::{
    desktop_db::{self, CommandError, Result},
    native_windows,
};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Deserialize)]
pub(crate) struct Settings {
    pub windows_enabled: bool,
    pub dingtalk_enabled: bool,
    pub notify_time: String,
    pub client_id: String,
    pub secret_dpapi: String,
    pub robot_code: String,
    pub user_id: String,
    pub revision: i64,
}
pub(crate) fn load(conn: &Connection) -> Result<Settings> {
    Ok(conn.query_row(
        "SELECT * FROM notification_settings WHERE id=1",
        [],
        |row| {
            Ok(Settings {
                windows_enabled: row.get("windows_enabled")?,
                dingtalk_enabled: row.get("dingtalk_enabled")?,
                notify_time: row.get("notify_time")?,
                client_id: row.get("client_id")?,
                secret_dpapi: row.get("secret_dpapi")?,
                robot_code: row.get("robot_code")?,
                user_id: row.get("user_id")?,
                revision: row.get("revision")?,
            })
        },
    )?)
}
fn worker_available(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT heartbeat >= ?1 FROM notification_worker WHERE id=1",
        [Utc::now().timestamp() - 90],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
fn public_settings(conn: &Connection) -> Result<Value> {
    let s = load(conn)?;
    Ok(
        json!({"windows_enabled":s.windows_enabled,"dingtalk_enabled":s.dingtalk_enabled,
        "notify_time":s.notify_time,"client_id":s.client_id,"secret_set":!s.secret_dpapi.is_empty(),"robot_code":s.robot_code,
        "user_id":s.user_id,"revision":s.revision,"worker_available":worker_available(conn)}),
    )
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    windows_enabled: Option<bool>,
    dingtalk_enabled: Option<bool>,
    client_id: Option<String>,
    notify_time: Option<String>,
    client_secret: Option<String>,
    robot_code: Option<String>,
    user_id: Option<String>,
    clear_secret: Option<bool>,
}
fn invalid(message: &str) -> CommandError {
    CommandError::new(422, message)
}
fn identifier(value: String) -> Result<String> {
    let value = value.trim();
    if value.len() > 256 || value.chars().any(char::is_control) {
        return Err(invalid("钉钉标识格式不正确。"));
    }
    Ok(value.into())
}
pub(crate) fn request(
    conn: &Connection,
    url: &tauri::Url,
    method: &str,
    data: &Value,
    revision: Option<i64>,
) -> Result<Value> {
    let path = url.path();
    match (method,path) {
        ("GET","/api/notifications/settings") => public_settings(conn),
        ("PUT","/api/notifications/settings") => {
            if data.as_object().is_none_or(|o|o.values().any(Value::is_null)){return Err(invalid("设置值不能为空。"));}
            let expected=revision.ok_or_else(||CommandError::new(428,"If-Match is required"))?;
            let patch:Changes=serde_json::from_value(data.clone()).map_err(|_|invalid("通知设置格式不正确。"))?;
            let mut s=load(conn)?;
            if s.revision!=expected { return Err(CommandError::new(409,"通知设置已更新，请重新读取。")); }
            if let Some(v)=patch.windows_enabled { s.windows_enabled=v; }
            if let Some(v)=patch.dingtalk_enabled { s.dingtalk_enabled=v; }
            if let Some(v)=patch.notify_time {
                if v.len()!=5 || v.as_bytes()[2]!=b':' || !v.bytes().enumerate().all(|(i,b)|i==2 || b.is_ascii_digit()) || chrono::NaiveTime::parse_from_str(&v,"%H:%M").is_err(){return Err(invalid("请选择有效的通知时间。"));}
                s.notify_time=v;
            }
            if let Some(v)=patch.client_id {
                let v=identifier(v)?;
                if v!=s.client_id && patch.client_secret.as_deref().unwrap_or("").is_empty() && !s.secret_dpapi.is_empty() {
                    return Err(invalid("更换 Client ID 时请同时填写新的 Client Secret。"));
                }
                s.client_id=v;
            }
            if let Some(v)=patch.robot_code { s.robot_code=identifier(v)?; }
            if let Some(v)=patch.user_id { s.user_id=identifier(v)?; }
            if patch.clear_secret==Some(true) { s.secret_dpapi.clear(); }
            if let Some(v)=patch.client_secret.filter(|v|!v.is_empty()) {
                if v.len()>2048 || v.chars().any(char::is_control) { return Err(invalid("Client Secret 格式不正确。")); }
                s.secret_dpapi=crate::native_crypto::encoded(&native_windows::dpapi(v.as_bytes(),true)?);
            }
            if s.dingtalk_enabled && [&s.client_id,&s.secret_dpapi,&s.robot_code,&s.user_id].iter().any(|s|s.is_empty()) {
                return Err(invalid("请填写 Client ID、Client Secret、RobotCode 和接收人的 UserID。"));
            }
            if conn.execute("UPDATE notification_settings SET windows_enabled=?1,dingtalk_enabled=?2,client_id=?3,secret_dpapi=?4,robot_code=?5,user_id=?6,notify_time=?8,revision=revision+1 WHERE id=1 AND revision=?7",
                params![s.windows_enabled,s.dingtalk_enabled,s.client_id,s.secret_dpapi,s.robot_code,s.user_id,expected,s.notify_time])?!=1 {
                return Err(CommandError::new(409,"通知设置已更新，请重新读取。"));
            }
            public_settings(conn)
        },
        ("GET","/api/notifications/deliveries") => Ok(json!(desktop_db::query_rows(conn,
            "SELECT d.id,d.task_id,d.channel,d.state,d.attempts,d.error,d.updated_at,COALESCE(t.title,'通知测试') AS title FROM notification_deliveries d LEFT JOIN tasks t ON t.id=d.task_id ORDER BY d.id DESC LIMIT 30",[])?)),
        ("POST","/api/notifications/test") => {
            if !worker_available(conn) { return Err(CommandError::new(503,"请启动原生桌面工作台并保持托盘运行。")); }
            let channel=data.get("channel").and_then(Value::as_str).unwrap_or("");
            let s=load(conn)?;
            if !enabled(&s,channel) { return Err(invalid("请先保存并启用此通知渠道。")); }
            conn.execute("INSERT INTO notification_deliveries(channel) VALUES(?1)",[channel])?;
            Ok(json!({"id":conn.last_insert_rowid(),"state":"pending"}))
        },
        ("POST",p) if p.starts_with("/api/notifications/deliveries/") && p.ends_with("/retry") => {
            if !worker_available(conn) { return Err(CommandError::new(503,"请启动原生桌面工作台并保持托盘运行。")); }
            let id=p.trim_start_matches("/api/notifications/deliveries/").trim_end_matches("/retry").parse::<i64>().map_err(|_|invalid("通知记录不存在。"))?;
            let s=load(conn)?;
            let channel:String=conn.query_row("SELECT channel FROM notification_deliveries WHERE id=?1",[id],|r|r.get(0)).optional()?.ok_or_else(||CommandError::new(404,"通知记录不存在。"))?;
            if !enabled(&s,&channel) { return Err(invalid("请先保存并启用此通知渠道。")); }
            if conn.execute("UPDATE notification_deliveries SET state='pending',attempts=0,next_attempt=0,error='',updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND state='failed' AND (task_id IS NULL OR (reminder_date=date('now','localtime') AND EXISTS(SELECT 1 FROM tasks t WHERE t.id=task_id AND t.notification_version=notification_deliveries.reminder_version AND t.status!='已完成' AND date(t.due_date)<=date('now','localtime','+1 day'))))",[id])?!=1 {
                return Err(CommandError::new(409,"该提醒已取消或当前无需重试。"));
            }
            Ok(json!({"id":id,"state":"pending"}))
        },
        _=>Err(CommandError::new(404,"通知接口不存在。")),
    }
}
fn enabled(s: &Settings, channel: &str) -> bool {
    match channel {
        "windows" => s.windows_enabled,
        "dingtalk" => s.dingtalk_enabled,
        _ => false,
    }
}

pub(crate) fn tick(
    conn: &Connection,
    now: i64,
    mut send: impl FnMut(&Settings, &str, &str, &str) -> std::result::Result<(), String>,
) -> Result<()> {
    let started = std::time::Instant::now();
    conn.execute("INSERT INTO notification_worker(id,heartbeat) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat",[now])?;
    // Recover interrupted claims. A crash after remote acceptance can cause a duplicate;
    // these APIs cannot provide exactly-once delivery.
    conn.execute("UPDATE notification_deliveries SET state='failed',next_attempt=?1,error='上次发送中断，请重试。' WHERE state='sending' AND claimed_at < ?2",params![now,now-120])?;
    let s = load(conn)?;
    conn.execute("UPDATE notification_deliveries SET state='skipped',error='',updated_at=CURRENT_TIMESTAMP WHERE task_id IS NOT NULL AND state IN ('pending','failed') AND (reminder_date!=date(?1,'unixepoch','localtime') OR NOT EXISTS(SELECT 1 FROM tasks t WHERE t.id=task_id AND t.notification_version=notification_deliveries.reminder_version AND t.status!='已完成' AND date(t.due_date)<=date(?1,'unixepoch','localtime','+1 day')))",[now])?;
    for channel in ["windows", "dingtalk"] {
        if enabled(&s, channel) {
            conn.execute("INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel) SELECT id,notification_version,date(?2,'unixepoch','localtime'),?1 FROM tasks WHERE status!='已完成' AND date(due_date)<=date(?2,'unixepoch','localtime','+1 day') AND strftime('%H:%M',?2,'unixepoch','localtime')>=?3",params![channel,now,s.notify_time])?;
        }
    }
    let jobs=desktop_db::query_rows(conn,"SELECT id FROM notification_deliveries WHERE (state='pending' OR (state='failed' AND attempts<3 AND next_attempt<=?1)) AND ((channel='windows' AND ?2) OR (channel='dingtalk' AND ?3)) AND (task_id IS NULL OR strftime('%H:%M',?1,'unixepoch','localtime')>=?4) ORDER BY id LIMIT 20",params![now,s.windows_enabled,s.dingtalk_enabled,s.notify_time])?;
    for job in jobs {
        let current = now + started.elapsed().as_secs() as i64;
        conn.execute(
            "UPDATE notification_worker SET heartbeat=?1 WHERE id=1",
            [current],
        )?;
        let id = job["id"].as_i64().unwrap();
        let s = load(conn)?;
        let item=desktop_db::query_rows(conn,"SELECT d.*,t.title,t.due_date,t.status,t.notification_version AS current_version,date(t.due_date)<=date(?2,'unixepoch','localtime','+1 day') AS eligible, d.reminder_date=date(?2,'unixepoch','localtime') AS current_day, CAST(julianday(date(?2,'unixepoch','localtime'))-julianday(date(t.due_date)) AS INTEGER) AS overdue_days, strftime('%H:%M',?2,'unixepoch','localtime')>=?3 AS time_ready FROM notification_deliveries d LEFT JOIN tasks t ON t.id=d.task_id WHERE d.id=?1",params![id,current,s.notify_time])?;
        let Some(item) = item.first() else { continue };
        let channel = item["channel"].as_str().unwrap_or("");
        if !enabled(&s, channel) {
            continue;
        }
        if !item["task_id"].is_null()
            && (item["status"] == "已完成"
                || item["reminder_version"] != item["current_version"]
                || item["eligible"] != 1
                || item["current_day"] != 1)
        {
            conn.execute("UPDATE notification_deliveries SET state='skipped',error='',updated_at=CURRENT_TIMESTAMP WHERE id=?1",[id])?;
            continue;
        }
        if !item["task_id"].is_null() && item["time_ready"] != 1 {
            continue;
        }
        if conn.execute("UPDATE notification_deliveries SET state='sending',attempts=attempts+1,claimed_at=?2,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND (state='pending' OR (state='failed' AND attempts<3 AND next_attempt<=?2))",params![id,current])?!=1 {continue;}
        let title = if item["task_id"].is_null() {
            "DBA 工作台通知测试"
        } else {
            item["title"].as_str().unwrap_or("任务提醒")
        };
        let body = if item["task_id"].is_null() {
            "通知渠道已连接。这是一条测试消息。".to_string()
        } else {
            let due = item["due_date"].as_str().unwrap_or("");
            let days = item["overdue_days"].as_i64().unwrap_or(0);
            let state = if days < 0 {
                "明天截止".to_string()
            } else if days == 0 {
                "今天截止".to_string()
            } else {
                format!("已逾期 {days} 天")
            };
            format!("{state}\n截止日期：{due}")
        };
        let result = send(&s, channel, title, &body);
        let (state, error) = match result {
            Ok(()) => ("sent", String::new()),
            Err(error) => ("failed", error),
        };
        let attempts = item["attempts"].as_i64().unwrap_or(0) + 1;
        conn.execute("UPDATE notification_deliveries SET state=?2,error=?3,next_attempt=?4,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND state='sending'",params![id,state,error,current+if attempts==1{60}else{300}])?;
    }
    Ok(())
}

struct DingTalk {
    client: reqwest::blocking::Client,
    token: Option<(i64, i64, String)>,
    #[cfg(test)]
    endpoint: Option<String>,
}
impl DingTalk {
    fn post(
        &self,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> std::result::Result<Value, String> {
        let endpoint = "https://api.dingtalk.com";
        #[cfg(test)]
        let endpoint = self.endpoint.as_deref().unwrap_or(endpoint);
        let mut request = self.client.post(format!("{endpoint}{path}")).json(body);
        if let Some(token) = token {
            request = request.header("x-acs-dingtalk-access-token", token);
        }
        let response = request
            .send()
            .map_err(|_| "无法连接钉钉，请检查网络后重试。".to_string())?;
        let success = response.status().is_success();
        let value: Value = response
            .json()
            .map_err(|_| "钉钉返回了无效响应，请稍后重试。".to_string())?;
        if !success {
            // Remote messages may echo credentials or payloads. Show only a bounded code.
            let code = value["code"].as_str().unwrap_or("unknown");
            let code: String = code
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .take(100)
                .collect();
            return Err(format!(
                "钉钉拒绝请求（{code}），请核对凭据、机器人发送权限和应用可用范围。"
            ));
        }
        Ok(value)
    }
    fn send(&mut self, s: &Settings, title: &str, body: &str) -> std::result::Result<(), String> {
        let now = Utc::now().timestamp();
        if !self
            .token
            .as_ref()
            .is_some_and(|(revision, expires, _)| *revision == s.revision && *expires > now + 60)
        {
            let encrypted = crate::native_crypto::decoded(&s.secret_dpapi)
                .map_err(|_| "无法读取钉钉密钥，请重新保存。".to_string())?;
            let clear = native_windows::dpapi(&encrypted, false)
                .map_err(|_| "无法解密钉钉密钥，请在当前 Windows 账户下重新填写。".to_string())?;
            let secret =
                std::str::from_utf8(&clear).map_err(|_| "钉钉密钥格式不正确。".to_string())?;
            let value = self.post(
                "/v1.0/oauth2/accessToken",
                None,
                &json!({"appKey":s.client_id,"appSecret":secret}),
            )?;
            let token = value["accessToken"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "钉钉未返回访问凭证，请核对应用配置。".to_string())?;
            self.token = Some((
                s.revision,
                now + value["expireIn"].as_i64().unwrap_or(0).clamp(0, 7200),
                token.into(),
            ));
        }
        let token = &self.token.as_ref().unwrap().2;
        let result=self.post("/v1.0/robot/oToMessages/batchSend",Some(token),&json!({"robotCode":s.robot_code,"userIds":[s.user_id],"msgKey":"sampleText","msgParam":json!({"content":format!("{title}\n{body}")}).to_string()}));
        if result.is_err() {
            self.token = None;
        }
        let value = result?;
        if value["invalidStaffIdList"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
            || value["flowControlledStaffIdList"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            return Err("钉钉未接受此接收人，请核对 UserID、应用可用范围或发送频率。".into());
        }
        if value["processQueryKey"]
            .as_str()
            .filter(|v| !v.is_empty())
            .is_none()
        {
            return Err("钉钉未返回发送凭证，请稍后重试。".into());
        }
        Ok(())
    }
}
pub(crate) fn start(app: tauri::AppHandle, path: std::path::PathBuf) {
    std::thread::spawn(move || {
        let Ok(client) = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        else {
            return;
        };
        let mut ding = DingTalk {
            client,
            token: None,
            #[cfg(test)]
            endpoint: None,
        };
        loop {
            if let Ok(conn) = Connection::open(&path) {
                let _ = conn.busy_timeout(Duration::from_secs(5));
                let _ = conn.pragma_update(None, "foreign_keys", true);
                if tick(&conn, Utc::now().timestamp(), |s, channel, title, body| {
                    if channel == "dingtalk" {
                        ding.send(s, title, body)
                    } else {
                        let handle = app.clone();
                        tauri_winrt_notification::Toast::new("DBAWorkbench.Desktop")
                            .title(title)
                            .text1(body)
                            .on_activated(move |_| {
                                crate::open_workbench(&handle);
                                Ok(())
                            })
                            .show()
                            .map_err(|_| {
                                "Windows 通知提交失败，请检查系统通知设置及应用安装状态。".into()
                            })
                    }
                })
                .is_err()
                {
                    eprintln!("Could not check task notifications");
                }
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Db(std::path::PathBuf);
    impl Db {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("notification-tests-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("workspace.db");
            crate::migrations::migrate(&path).unwrap();
            Self(path)
        }
        fn conn(&self) -> Connection {
            let c = Connection::open(&self.0).unwrap();
            c.pragma_update(None, "foreign_keys", true).unwrap();
            c.busy_timeout(Duration::from_secs(5)).unwrap();
            c
        }
    }
    impl Drop for Db {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }
    fn at(c: &Connection, time: &str) -> i64 {
        c.query_row("SELECT unixepoch(?1,'utc')", [time], |r| r.get(0))
            .unwrap()
    }
    fn task(c: &Connection, due: Option<&str>, status: &str) -> i64 {
        c.execute(
            "INSERT INTO tasks(title,due_date,status) VALUES('通知测试任务',?1,?2)",
            params![due, status],
        )
        .unwrap();
        c.last_insert_rowid()
    }
    fn setting(c: &Connection) {
        let secret = crate::native_crypto::encoded(
            &native_windows::dpapi(b"test-only-secret", true).unwrap(),
        );
        c.execute("UPDATE notification_settings SET windows_enabled=1,dingtalk_enabled=1,client_id='test-client',robot_code='test-robot',user_id='self-user',secret_dpapi=?1",[secret]).unwrap();
    }
    fn call(
        c: &Connection,
        method: &str,
        path: &str,
        body: Value,
        revision: Option<i64>,
    ) -> Result<Value> {
        request(
            c,
            &tauri::Url::parse(&format!("http://local{path}")).unwrap(),
            method,
            &body,
            revision,
        )
    }
    #[test]
    fn notification_daily_policy_and_restart_deduplication() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        task(&c, Some("2026-12-05"), "待处理"); // tomorrow
        task(&c, Some("2026-12-04"), "进行中"); // today
        task(&c, Some("2026-12-01"), "待处理"); // overdue
        task(&c, Some("2026-12-06"), "待处理"); // not eligible yet
        task(&c, Some("2026-12-04"), "已完成");
        task(&c, None, "待处理");
        task(&c, Some("invalid"), "待处理");
        let mut sent = Vec::new();
        tick(&c, at(&c, "2026-12-04 09:29:59"), |_, _, _, _| {
            panic!("too early")
        })
        .unwrap();
        tick(&c, at(&c, "2026-12-04 09:30:00"), |_, ch, _, body| {
            sent.push((ch.to_string(), body.to_string()));
            Ok(())
        })
        .unwrap();
        assert_eq!(sent.len(), 6);
        assert!(sent.iter().any(|(_, b)| b.contains("明天截止")));
        assert!(sent.iter().any(|(_, b)| b.contains("今天截止")));
        assert!(sent.iter().any(|(_, b)| b.contains("已逾期 3 天")));
        drop(c);
        let c = db.conn();
        tick(&c, at(&c, "2026-12-04 18:30:00"), |_, _, _, _| {
            panic!("repeat after restart")
        })
        .unwrap();
        tick(&c, at(&c, "2026-12-05 09:29:00"), |_, _, _, _| {
            panic!("tomorrow too early")
        })
        .unwrap();
        let mut count = 0;
        tick(&c, at(&c, "2026-12-05 11:00:00"), |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 8);
    }
    #[test]
    fn notification_channels_retry_independently_and_stop_after_three_attempts() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        task(&c, Some("2026-12-04"), "待处理");
        let now = at(&c, "2026-12-04 09:30:00");
        let mut windows = 0;
        let mut ding = 0;
        for offset in [0, 10, 60, 360, 900] {
            tick(&c, now + offset, |_, ch, _, _| {
                if ch == "windows" {
                    windows += 1;
                    Ok(())
                } else {
                    ding += 1;
                    Err("模拟断网".into())
                }
            })
            .unwrap();
        }
        assert_eq!((windows, ding), (1, 3));
        let mut count = 0;
        tick(&c, at(&c, "2026-12-05 10:30:00"), |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
    }
    #[test]
    fn notification_completion_reschedule_and_deletion_cancel_pending_jobs() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        let id = task(&c, Some("2026-12-04"), "待处理");
        let now = at(&c, "2026-12-04 10:00:00");
        tick(&c, now, |_, _, _, _| Err("模拟断网".into())).unwrap();
        c.execute("UPDATE tasks SET due_date='2026-12-20' WHERE id=?1", [id])
            .unwrap();
        tick(&c, now + 360, |_, _, _, _| panic!("rescheduled")).unwrap();
        c.execute(
            "UPDATE tasks SET due_date='2026-12-04',status='已完成' WHERE id=?1",
            [id],
        )
        .unwrap();
        tick(&c, now + 720, |_, _, _, _| panic!("completed")).unwrap();
        c.execute("UPDATE tasks SET status='待处理' WHERE id=?1", [id])
            .unwrap();
        let mut count = 0;
        tick(&c, now + 900, |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
        c.execute("DELETE FROM tasks WHERE id=?1", [id]).unwrap();
        assert_eq!(
            c.query_row("SELECT count(*) FROM notification_deliveries", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn notification_midnight_cancels_yesterdays_failed_deliveries() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        task(&c, Some("2026-12-04"), "待处理");
        tick(&c, at(&c, "2026-12-04 23:59:00"), |_, _, _, _| {
            Err("模拟断网".into())
        })
        .unwrap();
        tick(&c, at(&c, "2026-12-05 00:05:00"), |_, _, _, _| {
            panic!("stale retry")
        })
        .unwrap();
        let mut count = 0;
        tick(&c, at(&c, "2026-12-05 09:30:00"), |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
    }
    #[test]
    fn notification_settings_encrypt_secret_validate_conflicts_and_clear() {
        let db = Db::new();
        let c = db.conn();
        let s = call(&c, "GET", "/api/notifications/settings", Value::Null, None).unwrap();
        assert_eq!(s["secret_set"], false);
        let body = json!({"dingtalk_enabled":true,"client_id":"test-client","client_secret":"isolated-test-secret","robot_code":"test-robot","user_id":"test-user"});
        let result = call(
            &c,
            "PUT",
            "/api/notifications/settings",
            body.clone(),
            Some(1),
        )
        .unwrap();
        assert!(!result.to_string().contains("isolated-test-secret"));
        assert!(result.get("secret_dpapi").is_none());
        assert_eq!(result["secret_set"], true);
        let encrypted = load(&c).unwrap().secret_dpapi;
        assert_ne!(encrypted, "isolated-test-secret");
        assert_eq!(
            &*native_windows::dpapi(&crate::native_crypto::decoded(&encrypted).unwrap(), false)
                .unwrap(),
            b"isolated-test-secret"
        );
        assert!(call(&c, "PUT", "/api/notifications/settings", body, Some(1)).is_err());
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"client_id":"other"}),
            Some(2)
        )
        .is_err());
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"windows_enabled":null}),
            Some(2)
        )
        .is_err());
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"clear_secret":true}),
            Some(2)
        )
        .is_err());
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"dingtalk_enabled":false,"clear_secret":true}),
            Some(2),
        )
        .unwrap();
        assert_eq!(load(&c).unwrap().secret_dpapi, "");
    }
    #[test]
    fn notification_test_requires_worker_and_records_actual_failure() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        assert!(call(
            &c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"windows"}),
            None
        )
        .is_err());
        tick(&c, Utc::now().timestamp(), |_, _, _, _| Ok(())).unwrap();
        let id = call(
            &c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"windows"}),
            None,
        )
        .unwrap()["id"]
            .as_i64()
            .unwrap();
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            Err("模拟系统拒绝".into())
        })
        .unwrap();
        let rows = call(
            &c,
            "GET",
            "/api/notifications/deliveries",
            Value::Null,
            None,
        )
        .unwrap();
        assert_eq!(rows[0]["state"], "failed");
        assert_eq!(rows[0]["error"], "模拟系统拒绝");
        call(
            &c,
            "POST",
            &format!("/api/notifications/deliveries/{id}/retry"),
            json!({}),
            None,
        )
        .unwrap();
        tick(&c, Utc::now().timestamp(), |_, _, _, _| Ok(())).unwrap();
        assert_eq!(
            call(
                &c,
                "GET",
                "/api/notifications/deliveries",
                Value::Null,
                None
            )
            .unwrap()[0]["state"],
            "sent"
        );
    }
    #[test]
    fn notification_claim_prevents_duplicate_worker_delivery_without_holding_db_lock() {
        let db = Db::new();
        let c = db.conn();
        let other = db.conn();
        c.execute("UPDATE notification_settings SET windows_enabled=1", [])
            .unwrap();
        task(&c, Some("2026-12-04"), "待处理");
        let now = at(&c, "2026-12-04 10:00:00");
        let mut count = 0;
        tick(&c, now, |_, _, _, _| {
            count += 1;
            tick(&other, now, |_, _, _, _| panic!("already claimed")).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 1);
    }
    #[test]
    fn notification_disabled_channel_backlog_does_not_block_enabled_channel() {
        let db = Db::new();
        let c = db.conn();
        c.execute("UPDATE notification_settings SET windows_enabled=1", [])
            .unwrap();
        for _ in 0..25 {
            c.execute(
                "INSERT INTO notification_deliveries(channel) VALUES('dingtalk')",
                [],
            )
            .unwrap();
        }
        c.execute(
            "INSERT INTO notification_deliveries(channel) VALUES('windows')",
            [],
        )
        .unwrap();
        let mut count = 0;
        tick(&c, Utc::now().timestamp(), |_, channel, _, _| {
            assert_eq!(channel, "windows");
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 1);
    }
    #[test]
    fn notification_custom_time_defers_pending_retries_and_does_not_resend_today() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        task(&c, Some("2026-12-04"), "待处理");
        tick(&c, at(&c, "2026-12-04 09:30:00"), |_, _, _, _| {
            Err("模拟断网".into())
        })
        .unwrap();
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"14:45"}),
            Some(1),
        )
        .unwrap();
        tick(&c, at(&c, "2026-12-04 12:00:00"), |_, _, _, _| {
            panic!("before custom time")
        })
        .unwrap();
        let mut count = 0;
        tick(&c, at(&c, "2026-12-04 14:45:00"), |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"08:00"}),
            Some(2),
        )
        .unwrap();
        tick(&c, at(&c, "2026-12-04 15:00:00"), |_, _, _, _| {
            panic!("already sent today")
        })
        .unwrap();
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"25:00"}),
            Some(3)
        )
        .is_err());
    }
    #[test]
    fn notification_dingtalk_protocol_caches_token_and_rejects_partial_failure() {
        let db = Db::new();
        let c = db.conn();
        call(&c,"PUT","/api/notifications/settings",json!({"dingtalk_enabled":true,"client_id":"test-client","client_secret":"isolated-test-secret","robot_code":"test-robot","user_id":"self-user"}),Some(1)).unwrap();
        let config = load(&c).unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.server_addr());
        let handler = std::thread::spawn(move || {
            for index in 0..4 {
                let mut request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("expected request");
                assert_eq!(request.method(), &tiny_http::Method::Post);
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                let body: Value = serde_json::from_str(&body).unwrap();
                let reply = if index == 0 {
                    assert_eq!(request.url(), "/v1.0/oauth2/accessToken");
                    assert_eq!(body["appKey"], "test-client");
                    assert_eq!(body["appSecret"], "isolated-test-secret");
                    json!({"accessToken":"test-access-token","expireIn":7200})
                } else {
                    assert_eq!(request.url(), "/v1.0/robot/oToMessages/batchSend");
                    assert!(request
                        .headers()
                        .iter()
                        .any(|h| h.field.equiv("x-acs-dingtalk-access-token")
                            && h.value.as_str() == "test-access-token"));
                    assert_eq!(body["robotCode"], "test-robot");
                    assert_eq!(body["userIds"], json!(["self-user"]));
                    assert_eq!(body["msgKey"], "sampleText");
                    let param: Value =
                        serde_json::from_str(body["msgParam"].as_str().unwrap()).unwrap();
                    assert!(param["content"].as_str().unwrap().contains("通知测试"));
                    if index == 3 {
                        json!({"processQueryKey":"rejected","invalidStaffIdList":["self-user"]})
                    } else {
                        json!({"processQueryKey":"accepted"})
                    }
                };
                request
                    .respond(
                        tiny_http::Response::from_string(reply.to_string()).with_header(
                            tiny_http::Header::from_bytes("Content-Type", "application/json")
                                .unwrap(),
                        ),
                    )
                    .unwrap();
            }
        });
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let mut sender = DingTalk {
            client,
            token: None,
            endpoint: Some(endpoint),
        };
        sender.send(&config, "通知测试", "内容").unwrap();
        sender.send(&config, "通知测试", "内容").unwrap();
        assert!(sender
            .send(&config, "通知测试", "内容")
            .unwrap_err()
            .contains("接收人"));
        handler.join().unwrap();
    }
    #[test]
    #[ignore = "Submits a visible Windows system test notification"]
    fn notification_windows_system_submission() {
        tauri_winrt_notification::Toast::new("DBAWorkbench.Desktop")
            .title("DBA 工作台通知测试")
            .text1("Windows 系统通知通道测试，不涉及真实任务或钉钉消息。")
            .show()
            .expect("Windows must accept the toast");
    }
}
