//! One native worker owns delivery in both desktop and browser mode.
//! HTTP and IPC enqueue tests; no network request holds a UI/runtime mutex or DB transaction.
use crate::{
    desktop_db::{self, CommandError, Result},
    native_windows,
};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Settings {
    pub windows_enabled: bool,
    pub dingtalk_enabled: bool,
    pub notify_time: String,
    pub client_id: String,
    pub secret_dpapi: String,
    #[serde(default)]
    pub phone_dpapi: String,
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
                phone_dpapi: row.get("phone_dpapi")?,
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
    let phone = if s.phone_dpapi.is_empty() {
        Some(String::new())
    } else {
        crate::native_crypto::decoded(&s.phone_dpapi)
            .ok()
            .and_then(|value| native_windows::dpapi(&value, false).ok())
            .and_then(|value| String::from_utf8(value.to_vec()).ok())
    };
    Ok(
        json!({"phone":phone.as_deref().unwrap_or(""),"phone_unavailable":phone.is_none(),"windows_enabled":s.windows_enabled,"dingtalk_enabled":s.dingtalk_enabled,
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
    test_delivery_id: Option<i64>,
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
fn apply_changes(mut s: Settings, patch: Changes, require_config: bool) -> Result<Settings> {
    if let Some(v) = patch.windows_enabled {
        s.windows_enabled = v;
    }
    if let Some(v) = patch.dingtalk_enabled {
        s.dingtalk_enabled = v;
    }
    if let Some(v) = patch.notify_time {
        if v.len() != 5
            || v.as_bytes()[2] != b':'
            || !v
                .bytes()
                .enumerate()
                .all(|(i, b)| i == 2 || b.is_ascii_digit())
            || chrono::NaiveTime::parse_from_str(&v, "%H:%M").is_err()
        {
            return Err(invalid("请选择有效的通知时间。"));
        }
        s.notify_time = v;
    }
    if let Some(v) = patch.client_id {
        let v = identifier(v)?;
        if v != s.client_id
            && patch.client_secret.as_deref().unwrap_or("").is_empty()
            && !s.secret_dpapi.is_empty()
        {
            return Err(invalid("更换 Client ID 时请同时填写新的 Client Secret。"));
        }
        s.client_id = v;
    }
    if let Some(v) = patch.robot_code {
        s.robot_code = identifier(v)?;
    }
    if let Some(v) = patch.user_id {
        s.user_id = identifier(v)?;
    }
    if patch.clear_secret == Some(true) {
        if s.dingtalk_enabled {
            return Err(invalid("请先关闭钉钉通知再清除密钥。"));
        }
        s.secret_dpapi.clear();
    }
    if let Some(v) = patch.client_secret.filter(|v| !v.is_empty()) {
        if v.len() > 2048 || v.chars().any(char::is_control) {
            return Err(invalid("Client Secret 格式不正确。"));
        }
        s.secret_dpapi = crate::native_crypto::encoded(&native_windows::dpapi(v.as_bytes(), true)?);
    }
    if require_config
        && s.dingtalk_enabled
        && [&s.client_id, &s.secret_dpapi, &s.robot_code, &s.user_id]
            .iter()
            .any(|s| s.is_empty())
    {
        return Err(invalid(
            "请填写 Client ID、Client Secret、RobotCode 并绑定接收人。",
        ));
    }
    Ok(s)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftConfiguration {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    robot_code: String,
    user_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestMessage {
    channel: String,
    configuration: Option<DraftConfiguration>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingConfiguration {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    robot_code: String,
    phone: String,
}
pub(crate) struct Binding {
    candidate: Settings,
    phone: zeroize::Zeroizing<String>,
}
pub(crate) fn prepare_binding(
    conn: &Connection,
    data: &Value,
    revision: Option<i64>,
) -> Result<Binding> {
    if !worker_available(conn) {
        return Err(CommandError::new(
            503,
            "请启动原生桌面工作台并保持托盘运行。",
        ));
    }
    let expected =
        revision.ok_or_else(|| CommandError::new(428, "缺少记录版本，请刷新后重试。"))?;
    let body: BindingConfiguration =
        serde_json::from_value(data.clone()).map_err(|_| invalid("手机号绑定格式不正确。"))?;
    let phone = body.phone.trim();
    let digits = phone.strip_prefix('+').unwrap_or(phone);
    if !(7..=20).contains(&digits.len()) || !digits.bytes().all(|v| v.is_ascii_digit()) {
        return Err(invalid("请填写有效的接收手机号。"));
    }
    let saved = load(conn)?;
    if saved.revision != expected {
        return Err(CommandError::new(409, "通知设置已更新，请核对后重试。"));
    }
    let mut candidate = apply_changes(
        saved,
        Changes {
            dingtalk_enabled: Some(true),
            client_id: Some(body.client_id),
            client_secret: Some(body.client_secret),
            robot_code: Some(body.robot_code),
            user_id: Some("pending-lookup".into()),
            ..Default::default()
        },
        true,
    )?;
    candidate.phone_dpapi =
        crate::native_crypto::encoded(&native_windows::dpapi(phone.as_bytes(), true)?);
    Ok(Binding {
        candidate,
        phone: zeroize::Zeroizing::new(phone.to_string()),
    })
}
pub(crate) fn resolve_binding(mut binding: Binding) -> Result<Binding> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| CommandError::storage())?;
    let mut sender = DingTalk {
        client,
        token: None,
        #[cfg(test)]
        endpoint: None,
    };
    binding.candidate.user_id = sender
        .lookup_user_id(&binding.candidate, &binding.phone)
        .map_err(|error| CommandError::new(422, error))?;
    binding.phone.clear();
    Ok(binding)
}
pub(crate) fn enqueue_binding(conn: &Connection, binding: Binding) -> Result<Value> {
    if load(conn)?.revision != binding.candidate.revision {
        return Err(CommandError::new(409, "通知设置已更新，请核对后重试。"));
    }
    if !worker_available(conn) {
        return Err(CommandError::new(
            503,
            "通知后台已停止，请启动工作台后重试。",
        ));
    }
    let snapshot =
        serde_json::to_string(&binding.candidate).map_err(|_| CommandError::storage())?;
    conn.execute("INSERT INTO notification_deliveries(channel,draft_test,draft_config) VALUES('dingtalk',1,?1)",[snapshot])?;
    Ok(json!({"id":conn.last_insert_rowid(),"state":"pending"}))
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
            let expected=revision.ok_or_else(||CommandError::new(428,"缺少记录版本，请刷新后重试。"))?;
            let mut patch:Changes=serde_json::from_value(data.clone()).map_err(|_|invalid("通知设置格式不正确。"))?;
            let mut s=load(conn)?;
            if s.revision!=expected { return Err(CommandError::new(409,"通知设置已更新，请重新读取。")); }
            let requires_test=patch.client_id.is_some() || patch.client_secret.is_some() || patch.robot_code.is_some() || patch.user_id.is_some();
            let test_id=patch.test_delivery_id;
            let proof:Option<String>=if requires_test {conn.query_row("SELECT draft_config FROM notification_deliveries WHERE id=?1 AND draft_test=1 AND state='sent' AND created_at>=datetime('now','-15 minutes')",[test_id],|r|r.get(0)).optional()?}else{None};
            let tested=proof.and_then(|value|serde_json::from_str::<Settings>(&value).ok());
            if patch.user_id.is_none() && requires_test {patch.user_id=tested.as_ref().map(|value|value.user_id.clone());}
            s=apply_changes(s,patch,requires_test)?;
            if let Some(value)=tested.as_ref() {s.phone_dpapi=value.phone_dpapi.clone();}
            if requires_test {
                let matches=tested.is_some_and(|tested| {
                    if s.client_id!=tested.client_id || s.robot_code!=tested.robot_code || s.user_id!=tested.user_id {return false;}
                    let clear=|encoded:&str|crate::native_crypto::decoded(encoded).ok().and_then(|v|native_windows::dpapi(&v,false).ok());
                    let secret=clear(&s.secret_dpapi);
                    secret.is_some() && secret==clear(&tested.secret_dpapi)
                });
                if !matches {return Err(invalid("请先测试当前钉钉配置，测试成功后再保存。"));}
            }
            if conn.execute("UPDATE notification_settings SET windows_enabled=?1,dingtalk_enabled=?2,client_id=?3,secret_dpapi=?4,robot_code=?5,user_id=?6,notify_time=?8,phone_dpapi=?9,revision=revision+1 WHERE id=1 AND revision=?7",
                params![s.windows_enabled,s.dingtalk_enabled,s.client_id,s.secret_dpapi,s.robot_code,s.user_id,expected,s.notify_time,s.phone_dpapi])?!=1 {
                return Err(CommandError::new(409,"通知设置已更新，请重新读取。"));
            }
            if requires_test {conn.execute("UPDATE notification_deliveries SET draft_config='' WHERE id=?1",[test_id])?;}
            public_settings(conn)
        },
        ("GET","/api/notifications/deliveries") => Ok(json!(desktop_db::query_rows(conn,
            "SELECT d.id,d.task_id,d.channel,d.state,d.attempts,d.draft_test,d.error,d.updated_at,COALESCE(t.title,'通知测试') AS title FROM notification_deliveries d LEFT JOIN tasks t ON t.id=d.task_id ORDER BY d.id DESC LIMIT 30",[])?)),
        ("GET",p) if p.starts_with("/api/notifications/deliveries/") => {
            let id=p.trim_start_matches("/api/notifications/deliveries/").parse::<i64>().map_err(|_|invalid("通知记录不存在。"))?;
            desktop_db::query_rows(conn,"SELECT d.id,d.task_id,d.channel,d.state,d.attempts,d.draft_test,d.error,d.updated_at,COALESCE(t.title,'通知测试') AS title FROM notification_deliveries d LEFT JOIN tasks t ON t.id=d.task_id WHERE d.id=?1",[id])?.into_iter().next().ok_or_else(||CommandError::new(404,"通知记录不存在。"))
        },
        ("POST","/api/notifications/test") => {
            if !worker_available(conn) { return Err(CommandError::new(503,"请启动原生桌面工作台并保持托盘运行。")); }
            let body:TestMessage=serde_json::from_value(data.clone()).map_err(|_|invalid("通知测试格式不正确。"))?;
            let s=load(conn)?;
            if let Some(draft)=body.configuration {
                if body.channel!="dingtalk" {return Err(invalid("仅钉钉支持测试未保存的配置。"));}
                let candidate=apply_changes(s,Changes{dingtalk_enabled:Some(true),client_id:Some(draft.client_id),client_secret:Some(draft.client_secret),robot_code:Some(draft.robot_code),user_id:Some(draft.user_id),..Default::default()},true)?;
                let snapshot=serde_json::to_string(&candidate).map_err(|_|CommandError::storage())?;
                conn.execute("INSERT INTO notification_deliveries(channel,draft_test,draft_config) VALUES('dingtalk',1,?1)",[snapshot])?;
            } else {
                if !enabled(&s,&body.channel) { return Err(invalid("请先完成此通知渠道的配置并开启通知。")); }
                conn.execute("INSERT INTO notification_deliveries(channel) VALUES(?1)",[body.channel])?;
            }
            Ok(json!({"id":conn.last_insert_rowid(),"state":"pending"}))
        },
        ("POST",p) if p.starts_with("/api/notifications/deliveries/") && p.ends_with("/retry") => {
            if !worker_available(conn) { return Err(CommandError::new(503,"请启动原生桌面工作台并保持托盘运行。")); }
            let id=p.trim_start_matches("/api/notifications/deliveries/").trim_end_matches("/retry").parse::<i64>().map_err(|_|invalid("通知记录不存在。"))?;
            let s=load(conn)?;
            let (channel,draft):(String,bool)=conn.query_row("SELECT channel,draft_test FROM notification_deliveries WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(||CommandError::new(404,"通知记录不存在。"))?;
            if draft {return Err(CommandError::new(409,"请使用当前表单重新测试钉钉配置。"));}
            if !enabled(&s,&channel) { return Err(invalid("请先完成此通知渠道的配置并开启通知。")); }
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
        "dingtalk" => {
            s.dingtalk_enabled
                && [&s.client_id, &s.secret_dpapi, &s.robot_code, &s.user_id]
                    .iter()
                    .all(|value| !value.is_empty())
        }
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
    conn.execute("UPDATE notification_deliveries SET state=CASE WHEN state IN ('pending','failed') THEN 'skipped' ELSE state END,draft_config='',error=CASE WHEN state IN ('pending','failed') THEN '测试已过期，请重新测试。' ELSE error END,updated_at=CURRENT_TIMESTAMP WHERE draft_test=1 AND draft_config!='' AND created_at<datetime(?1,'unixepoch','-15 minutes')",[now])?;
    let s = load(conn)?;
    conn.execute("UPDATE notification_deliveries SET state='skipped',error='',updated_at=CURRENT_TIMESTAMP WHERE task_id IS NOT NULL AND state IN ('pending','failed') AND (reminder_date!=date(?1,'unixepoch','localtime') OR NOT EXISTS(SELECT 1 FROM tasks t WHERE t.id=task_id AND t.notification_version=notification_deliveries.reminder_version AND t.status!='已完成' AND date(t.due_date)<=date(?1,'unixepoch','localtime','+1 day')))",[now])?;
    for channel in ["windows", "dingtalk"] {
        if enabled(&s, channel) {
            conn.execute("INSERT OR IGNORE INTO notification_deliveries(task_id,reminder_version,reminder_date,channel) SELECT id,notification_version,date(?2,'unixepoch','localtime'),?1 FROM tasks WHERE status!='已完成' AND date(due_date)<=date(?2,'unixepoch','localtime','+1 day') AND strftime('%H:%M',?2,'unixepoch','localtime')>=?3",params![channel,now,s.notify_time])?;
        }
    }
    let jobs=desktop_db::query_rows(conn,"SELECT id FROM notification_deliveries WHERE (state='pending' OR (state='failed' AND attempts<3 AND next_attempt<=?1)) AND (draft_test=1 OR (channel='windows' AND ?2) OR (channel='dingtalk' AND ?3)) AND (task_id IS NULL OR immediate=1 OR strftime('%H:%M',?1,'unixepoch','localtime')>=?4) ORDER BY id LIMIT 20",params![now,s.windows_enabled,enabled(&s,"dingtalk"),s.notify_time])?;
    for job in jobs {
        let current = now + started.elapsed().as_secs() as i64;
        conn.execute(
            "UPDATE notification_worker SET heartbeat=?1 WHERE id=1",
            [current],
        )?;
        let id = job["id"].as_i64().unwrap();
        let mut s = load(conn)?;
        let item=desktop_db::query_rows(conn,"SELECT d.*,t.title,t.due_date,t.status,t.notification_version AS current_version,date(t.due_date)<=date(?2,'unixepoch','localtime','+1 day') AS eligible, d.reminder_date=date(?2,'unixepoch','localtime') AS current_day, CAST(julianday(date(?2,'unixepoch','localtime'))-julianday(date(t.due_date)) AS INTEGER) AS overdue_days, strftime('%H:%M',?2,'unixepoch','localtime')>=?3 AS time_ready FROM notification_deliveries d LEFT JOIN tasks t ON t.id=d.task_id WHERE d.id=?1",params![id,current,s.notify_time])?;
        let Some(item) = item.first() else { continue };
        let channel = item["channel"].as_str().unwrap_or("");
        let draft_test = item["draft_test"] == 1;
        if draft_test {
            let snapshot = item["draft_config"].as_str().unwrap_or("");
            match serde_json::from_str::<Settings>(snapshot) {
                Ok(mut candidate) if channel == "dingtalk" => {
                    // Each draft gets its own OAuth cache identity, separate from live settings.
                    candidate.revision = -id;
                    s = candidate;
                }
                _ => {
                    conn.execute("UPDATE notification_deliveries SET state='failed',attempts=3,draft_config='',error='测试配置已失效，请重新测试。' WHERE id=?1",[id])?;
                    continue;
                }
            }
        } else if !enabled(&s, channel) {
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
        if !item["task_id"].is_null() && item["immediate"] != 1 && item["time_ready"] != 1 {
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
        conn.execute("UPDATE notification_deliveries SET state=?2,error=?3,next_attempt=?4,draft_config=CASE WHEN draft_test=1 AND ?2!='sent' THEN '' ELSE draft_config END,attempts=CASE WHEN draft_test=1 AND ?2='failed' THEN 3 ELSE attempts END,updated_at=CURRENT_TIMESTAMP WHERE id=?1 AND state='sending'",params![id,state,error,current+if attempts==1{60}else{300}])?;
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
            let hint = if path.ends_with("batchSend") {
                "请核对 qyapi_robot_sendmsg 权限和应用可用范围"
            } else {
                "请核对 Client ID 和 Client Secret"
            };
            return Err(format!("钉钉拒绝请求（{code}），{hint}。"));
        }
        Ok(value)
    }
    fn access_token(&mut self, s: &Settings) -> std::result::Result<String, String> {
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
        Ok(self.token.as_ref().unwrap().2.clone())
    }
    fn lookup_user_id(&mut self, s: &Settings, phone: &str) -> std::result::Result<String, String> {
        let token = self
            .access_token(s)
            .map_err(|error| format!("获取访问令牌失败：{error}"))?;
        let endpoint = "https://oapi.dingtalk.com";
        #[cfg(test)]
        let endpoint = self.endpoint.as_deref().unwrap_or(endpoint);
        let response = self
            .client
            .post(format!("{endpoint}/topapi/v2/user/getbymobile"))
            .query(&[("access_token", token)])
            .json(&json!({"mobile":phone}))
            .send()
            .map_err(|_| "查询接收人失败：无法连接钉钉，请检查网络后重试。".to_string())?;
        let success = response.status().is_success();
        let value: Value = response
            .json()
            .map_err(|_| "查询接收人失败：钉钉响应无效，请重试。".to_string())?;
        if !success || (value["errcode"] != 0 && value["errcode"] != "0") {
            let raw = value
                .get("code")
                .or_else(|| value.get("errcode"))
                .cloned()
                .unwrap_or(json!("unknown"));
            let code: String = raw
                .to_string()
                .chars()
                .filter(|v| v.is_ascii_alphanumeric() || matches!(v, '.' | '_' | '-'))
                .take(100)
                .collect();
            return Err(format!("查询接收人失败（{code}），请核对 qyapi_get_member_by_mobile 权限、手机号及通讯录授权范围。"));
        }
        identifier(value["result"]["userid"].as_str().unwrap_or("").to_string())
            .map_err(|_| "查询接收人失败：用户标识无效，请核对通讯录授权范围。".to_string())
            .and_then(|id| {
                if id.is_empty() {
                    Err("查询接收人失败：未返回用户标识，请核对手机号和通讯录授权范围。".into())
                } else {
                    Ok(id)
                }
            })
    }
    fn send(&mut self, s: &Settings, title: &str, body: &str) -> std::result::Result<(), String> {
        let token = self.access_token(s)?;
        let result=self.post("/v1.0/robot/oToMessages/batchSend",Some(&token),&json!({"robotCode":s.robot_code,"userIds":[s.user_id],"msgKey":"sampleText","msgParam":json!({"content":format!("{title}\n{body}")}).to_string()}));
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
            return Err("钉钉未接受此接收人，请核对接收人、qyapi_robot_sendmsg 权限、应用可用范围或发送频率。".into());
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
    fn verified_save(c: &Connection, mut body: Value, revision: i64) -> Result<Value> {
        c.execute("INSERT INTO notification_worker VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat",[Utc::now().timestamp()]).unwrap();
        let queued = call(
            c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"dingtalk","configuration":{"client_id":body["client_id"],"client_secret":body["client_secret"],"robot_code":body["robot_code"],"user_id":body["user_id"]}}),
            None,
        )?;
        tick(c, Utc::now().timestamp(), |_, _, _, _| Ok(())).unwrap();
        body["test_delivery_id"] = queued["id"].clone();
        call(
            c,
            "PUT",
            "/api/notifications/settings",
            body,
            Some(revision),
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
    fn notification_secret_cannot_be_retrieved() {
        let db = Db::new();
        let c = db.conn();
        let path = "/api/notifications/settings/reveal-secret";
        assert!(call(&c, "POST", path, Value::Null, None).is_err());
        assert!(call(&c, "POST", path, Value::Null, Some(1)).is_err());
        let body = json!({"dingtalk_enabled":true,"client_id":"test-client","client_secret":"reveal-only-secret","robot_code":"test-robot","user_id":"self-user"});
        verified_save(&c, body, 1).unwrap();
        assert!(!public_settings(&c)
            .unwrap()
            .to_string()
            .contains("reveal-only-secret"));
        assert!(call(&c, "GET", path, Value::Null, Some(2)).is_err());
        assert!(call(&c, "POST", path, Value::Null, Some(1)).is_err());
        assert!(call(&c, "POST", path, Value::Null, Some(2)).is_err());
    }
    #[test]
    fn notification_settings_encrypt_secret_validate_conflicts_and_clear() {
        let db = Db::new();
        let c = db.conn();
        let s = call(&c, "GET", "/api/notifications/settings", Value::Null, None).unwrap();
        assert_eq!(s["secret_set"], false);
        let body = json!({"dingtalk_enabled":true,"client_id":"test-client","client_secret":"isolated-test-secret","robot_code":"test-robot","user_id":"test-user"});
        let result = verified_save(&c, body.clone(), 1).unwrap();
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
    fn notification_time_change_resends_all_enabled_channels_immediately() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        let today: String = c
            .query_row("SELECT date('now','localtime')", [], |r| r.get(0))
            .unwrap();
        task(&c, Some(&today), "待处理");
        task(&c, Some(&today), "已完成");
        task(&c, Some("2099-12-01"), "待处理");
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"23:59"}),
            Some(1),
        )
        .unwrap();
        let mut count = 0;
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 2);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"23:58"}),
            Some(2),
        )
        .unwrap();
        let mut repeated = 0;
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            repeated += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(repeated, 2);
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            panic!("ordinary tick must not repeat")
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
        verified_save(&c,json!({"dingtalk_enabled":true,"client_id":"test-client","client_secret":"isolated-test-secret","robot_code":"test-robot","user_id":"self-user"}),1).unwrap();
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
    fn notification_draft_test_uses_unsaved_credentials_and_requires_matching_success_before_save()
    {
        let db = Db::new();
        let c = db.conn();
        c.execute(
            "INSERT INTO notification_worker VALUES(1,?1)",
            [Utc::now().timestamp()],
        )
        .unwrap();
        let configuration = json!({"client_id":"draft-client","client_secret":"draft-only-secret","robot_code":"draft-robot","user_id":"draft-user"});
        let mut body = configuration.clone();
        body["dingtalk_enabled"] = json!(true);
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            body.clone(),
            Some(1)
        )
        .is_err());
        let queued = call(
            &c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"dingtalk","configuration":configuration}),
            None,
        )
        .unwrap();
        let id = queued["id"].as_i64().unwrap();
        body["test_delivery_id"] = json!(id);
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            body.clone(),
            Some(1)
        )
        .is_err());
        assert!(!load(&c).unwrap().dingtalk_enabled);
        let snapshot: String = c
            .query_row(
                "SELECT draft_config FROM notification_deliveries WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!snapshot.contains("draft-only-secret"));
        let mut sent = 0;
        tick(&c, Utc::now().timestamp(), |s, channel, _, _| {
            sent += 1;
            assert_eq!(channel, "dingtalk");
            assert_eq!(s.client_id, "draft-client");
            assert_eq!(s.user_id, "draft-user");
            assert_eq!(s.revision, -id);
            let clear = native_windows::dpapi(
                &crate::native_crypto::decoded(&s.secret_dpapi).unwrap(),
                false,
            )
            .unwrap();
            assert_eq!(&*clear, b"draft-only-secret");
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, 1);
        let result = call(
            &c,
            "GET",
            &format!("/api/notifications/deliveries/{id}"),
            Value::Null,
            None,
        )
        .unwrap();
        assert_eq!(result["state"], "sent");
        assert!(result.get("draft_config").is_none());
        assert!(!load(&c).unwrap().dingtalk_enabled);
        let mut altered = body.clone();
        altered["user_id"] = json!("changed-user");
        assert!(call(&c, "PUT", "/api/notifications/settings", altered, Some(1)).is_err());
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            body.clone(),
            Some(1),
        )
        .unwrap();
        assert!(load(&c).unwrap().dingtalk_enabled);
        assert!(call(&c, "PUT", "/api/notifications/settings", body, Some(2)).is_err());
        let snapshot: String = c
            .query_row(
                "SELECT draft_config FROM notification_deliveries WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(snapshot.is_empty());
    }
    #[test]
    fn notification_draft_failure_and_expiry_do_not_save_or_retry_old_credentials() {
        let db = Db::new();
        let c = db.conn();
        c.execute(
            "INSERT INTO notification_worker VALUES(1,?1)",
            [Utc::now().timestamp()],
        )
        .unwrap();
        let request = json!({"channel":"dingtalk","configuration":{"client_id":"draft-client","client_secret":"draft-secret","robot_code":"draft-robot","user_id":"draft-user"}});
        let first = call(&c, "POST", "/api/notifications/test", request.clone(), None).unwrap();
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            Err("模拟拒绝".into())
        })
        .unwrap();
        let id = first["id"].as_i64().unwrap();
        let result = call(
            &c,
            "GET",
            &format!("/api/notifications/deliveries/{id}"),
            Value::Null,
            None,
        )
        .unwrap();
        assert_eq!(result["state"], "failed");
        assert!(call(
            &c,
            "POST",
            &format!("/api/notifications/deliveries/{id}/retry"),
            json!({}),
            None
        )
        .is_err());
        tick(&c, Utc::now().timestamp() + 301, |_, _, _, _| {
            panic!("draft tests require explicit retesting")
        })
        .unwrap();
        let second = call(&c, "POST", "/api/notifications/test", request, None).unwrap();
        c.execute("UPDATE notification_deliveries SET created_at=datetime('now','-16 minutes') WHERE id=?1",[second["id"].as_i64().unwrap()]).unwrap();
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            panic!("expired test")
        })
        .unwrap();
        let count: i64 = c
            .query_row(
                "SELECT count(*) FROM notification_deliveries WHERE draft_config!=''",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        assert!(!load(&c).unwrap().dingtalk_enabled);
    }
    #[test]
    fn notification_phone_binding_resolves_then_tests_and_saves_without_plaintext_phone() {
        let db = Db::new();
        let c = db.conn();
        c.execute(
            "INSERT INTO notification_worker VALUES(1,?1)",
            [Utc::now().timestamp()],
        )
        .unwrap();
        let data = json!({"client_id":"phone-client","client_secret":"phone-secret","robot_code":"phone-robot","phone":"13800000000"});
        let mut binding = prepare_binding(&c, &data, Some(1)).unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.server_addr());
        let handler = std::thread::spawn(move || {
            for index in 0..2 {
                let mut request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                let mut text = String::new();
                request.as_reader().read_to_string(&mut text).unwrap();
                let body: Value = serde_json::from_str(&text).unwrap();
                let reply = if index == 0 {
                    assert_eq!(request.url(), "/v1.0/oauth2/accessToken");
                    assert_eq!(body["appSecret"], "phone-secret");
                    json!({"accessToken":"lookup-token","expireIn":7200})
                } else {
                    assert_eq!(
                        request.url(),
                        "/topapi/v2/user/getbymobile?access_token=lookup-token"
                    );
                    assert_eq!(body["mobile"], "13800000000");
                    json!({"errcode":0,"result":{"userid":"resolved-user"}})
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
        binding.candidate.user_id = sender
            .lookup_user_id(&binding.candidate, &binding.phone)
            .unwrap();
        binding.phone.clear();
        handler.join().unwrap();
        let queued = enqueue_binding(&c, binding).unwrap();
        let id = queued["id"].as_i64().unwrap();
        let snapshot: String = c
            .query_row(
                "SELECT draft_config FROM notification_deliveries WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!snapshot.contains("13800000000"));
        assert!(!snapshot.contains("phone-secret"));
        assert_eq!(load(&c).unwrap().user_id, "");
        let save = json!({"dingtalk_enabled":true,"client_id":"phone-client","client_secret":"phone-secret","robot_code":"phone-robot","test_delivery_id":id});
        assert!(call(
            &c,
            "PUT",
            "/api/notifications/settings",
            save.clone(),
            Some(1)
        )
        .is_err());
        tick(&c, Utc::now().timestamp(), |s, channel, _, _| {
            assert_eq!(channel, "dingtalk");
            assert_eq!(s.user_id, "resolved-user");
            Ok(())
        })
        .unwrap();
        call(&c, "PUT", "/api/notifications/settings", save, Some(1)).unwrap();
        assert_eq!(load(&c).unwrap().user_id, "resolved-user");
        let settings = call(&c, "GET", "/api/notifications/settings", Value::Null, None).unwrap();
        assert_eq!(settings["phone"], "13800000000");
        assert!(settings.get("phone_dpapi").is_none());
        let encoded = load(&c).unwrap().phone_dpapi;
        assert_ne!(encoded, "13800000000");
        let clear = native_windows::dpapi(&crate::native_crypto::decoded(&encoded).unwrap(), false)
            .unwrap();
        assert_eq!(&*clear, b"13800000000");
        drop(c);
        let c = db.conn();
        assert_eq!(
            call(&c, "GET", "/api/notifications/settings", Value::Null, None).unwrap()["phone"],
            "13800000000"
        );
    }
    #[test]
    fn notification_phone_binding_rejects_stale_results_and_preserves_previous_binding() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        c.execute(
            "INSERT INTO notification_worker VALUES(1,?1)",
            [Utc::now().timestamp()],
        )
        .unwrap();
        let data =
            json!({"client_id":"test-client","robot_code":"test-robot","phone":"13800000000"});
        let mut binding = prepare_binding(&c, &data, Some(1)).unwrap();
        binding.candidate.user_id = "replacement".into();
        binding.phone.clear();
        c.execute("UPDATE notification_settings SET revision=revision+1", [])
            .unwrap();
        assert!(enqueue_binding(&c, binding).is_err());
        assert_eq!(load(&c).unwrap().user_id, "self-user");
        assert!(prepare_binding(
            &c,
            &json!({"client_id":"test-client","robot_code":"test-robot","phone":"invalid"}),
            Some(2)
        )
        .is_err());
        assert_eq!(
            c.query_row("SELECT count(*) FROM notification_deliveries", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn notification_phone_lookup_error_names_permission_without_echoing_credentials_or_phone() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.server_addr());
        let handler = std::thread::spawn(move || {
            for index in 0..2 {
                let request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                let reply = if index == 0 {
                    json!({"accessToken":"sensitive-token","expireIn":7200})
                } else {
                    json!({"errcode":60011,"errmsg":"echo 13800000000 test-only-secret sensitive-token"})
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
        let error = sender
            .lookup_user_id(&load(&c).unwrap(), "13800000000")
            .unwrap_err();
        handler.join().unwrap();
        assert!(error.contains("qyapi_get_member_by_mobile"));
        assert!(error.contains("60011"));
        for sensitive in ["13800000000", "test-only-secret", "sensitive-token"] {
            assert!(!error.contains(sensitive));
        }
        assert_eq!(load(&c).unwrap().user_id, "self-user");
        assert_eq!(
            c.query_row("SELECT count(*) FROM notification_deliveries", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn notification_reenable_and_dingtalk_save_resend_the_affected_channel_before_daily_time() {
        let db = Db::new();
        let c = db.conn();
        setting(&c);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"23:59"}),
            Some(1),
        )
        .unwrap();
        let today: String = c
            .query_row("SELECT date('now','localtime')", [], |r| r.get(0))
            .unwrap();
        let id = task(&c, Some(&today), "待处理");
        task(&c, Some(&today), "已完成");
        task(&c, Some("2099-12-01"), "待处理");
        for channel in ["windows", "dingtalk"] {
            c.execute("INSERT INTO notification_deliveries(task_id,reminder_version,channel,state,attempts) VALUES(?1,1,?2,'sent',1)",params![id,channel]).unwrap();
        }
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"windows_enabled":false}),
            Some(2),
        )
        .unwrap();
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"windows_enabled":true}),
            Some(3),
        )
        .unwrap();
        let mut sent = Vec::new();
        tick(&c, Utc::now().timestamp(), |_, channel, _, _| {
            sent.push(channel.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec!["windows"]);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"dingtalk_enabled":false}),
            Some(4),
        )
        .unwrap();
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"dingtalk_enabled":true}),
            Some(5),
        )
        .unwrap();
        sent.clear();
        tick(&c, Utc::now().timestamp(), |_, channel, _, _| {
            sent.push(channel.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec!["dingtalk"]);
        // Testing a candidate does not change live settings or repeat task reminders.
        c.execute("INSERT INTO notification_worker VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat",[Utc::now().timestamp()]).unwrap();
        let draft = json!({"client_id":"test-client","client_secret":"test-only-secret","robot_code":"replacement-robot","user_id":"self-user"});
        let queued = call(
            &c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"dingtalk","configuration":draft}),
            None,
        )
        .unwrap();
        let mut tests = 0;
        tick(&c, Utc::now().timestamp(), |_, channel, title, _| {
            assert_eq!(channel, "dingtalk");
            assert!(title.contains("测试"));
            tests += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(tests, 1);
        call(&c,"PUT","/api/notifications/settings",json!({"client_id":"test-client","client_secret":"test-only-secret","robot_code":"replacement-robot","user_id":"self-user","test_delivery_id":queued["id"]}),Some(6)).unwrap();
        sent.clear();
        tick(&c, Utc::now().timestamp(), |s, channel, _, _| {
            assert_eq!(s.robot_code, "replacement-robot");
            sent.push(channel.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec!["dingtalk"]);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"windows_enabled":false}),
            Some(7),
        )
        .unwrap();
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"notify_time":"23:58"}),
            Some(8),
        )
        .unwrap();
        sent.clear();
        tick(&c, Utc::now().timestamp(), |_, channel, _, _| {
            sent.push(channel.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec!["dingtalk"]);
    }
    #[test]
    fn notification_switch_preferences_persist_before_setup_but_do_not_send_incomplete_dingtalk() {
        let db = Db::new();
        let c = db.conn();
        let today: String = c
            .query_row("SELECT date('now','localtime')", [], |r| r.get(0))
            .unwrap();
        task(&c, Some(&today), "待处理");
        let result = call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"dingtalk_enabled":true}),
            Some(1),
        )
        .unwrap();
        assert_eq!(result["dingtalk_enabled"], true);
        assert_eq!(result["secret_set"], false);
        tick(&c, Utc::now().timestamp(), |_, _, _, _| {
            panic!("configuration is not ready")
        })
        .unwrap();
        assert!(call(
            &c,
            "POST",
            "/api/notifications/test",
            json!({"channel":"dingtalk"}),
            None
        )
        .is_err());
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"windows_enabled":true}),
            Some(2),
        )
        .unwrap();
        let mut sent = Vec::new();
        tick(&c, Utc::now().timestamp(), |_, channel, _, _| {
            sent.push(channel.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec!["windows"]);
        call(
            &c,
            "PUT",
            "/api/notifications/settings",
            json!({"dingtalk_enabled":false}),
            Some(3),
        )
        .unwrap();
        assert!(!load(&c).unwrap().dingtalk_enabled);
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
