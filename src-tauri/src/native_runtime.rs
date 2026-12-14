use crate::desktop_db::Caller;
use crate::{
    desktop_db::{self, CommandError, Result, Workspace},
    native_crypto as crypto,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::State;
use zeroize::Zeroizing;

pub struct Grant {
    pub token_hash: String,
    pub expires: Instant,
    pub envelope: String,
    pub key: Zeroizing<Vec<u8>>,
}
pub struct Ticket {
    pub token_hash: String,
    pub expires: Instant,
    pub envelope: String,
}
pub struct RuntimeData {
    pub db: PathBuf,
    pub root: PathBuf,
    pub grants: HashMap<i64, Grant>,
    pub tickets: HashMap<i64, Ticket>,
    pub blocked: std::collections::HashSet<i64>,
    pub attempts: HashMap<String, (u32, Instant)>,
    pub files: crate::native_files::Files,
    pub settings: crate::native_settings::Settings,
}
pub struct NativeRuntime(pub Arc<tauri::async_runtime::Mutex<RuntimeData>>);
impl RuntimeData {
    pub fn new(db: PathBuf) -> Result<Self> {
        let root = db.parent().ok_or_else(CommandError::storage)?.to_path_buf();
        let attempt_file = root.join(".native-vault-attempts.json");
        crate::native_backups::safe_dir(&attempt_file)?;
        let saved: HashMap<String, (u32, i64)> = match std::fs::read(&attempt_file) {
            Ok(bytes) if bytes.len() <= 65536 => serde_json::from_slice(&bytes)
                .map_err(|_| CommandError::new(503, "无法读取保险箱验证记录。"))?,
            Ok(_) => return Err(CommandError::storage()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(_) => return Err(CommandError::storage()),
        };
        let now = chrono::Utc::now().timestamp();
        let attempts = saved
            .into_iter()
            .map(|(key, (count, deadline))| {
                (
                    key,
                    (
                        count,
                        Instant::now()
                            + Duration::from_secs(
                                deadline.saturating_sub(now).max(0).min(300) as u64
                            ),
                    ),
                )
            })
            .collect();
        Ok(Self {
            files: crate::native_files::Files::new(&root)?,
            settings: crate::native_settings::Settings::new(&root),
            db,
            root,
            grants: HashMap::new(),
            tickets: HashMap::new(),
            blocked: Default::default(),
            attempts,
        })
    }
    pub fn limit(&self, key: &str) -> Result<()> {
        if let Some((_, deadline)) = self.attempts.get(key) {
            if *deadline > Instant::now() {
                return Err(CommandError::new(429, "验证次数过多，请稍后重试。"));
            }
        }
        Ok(())
    }
    pub fn failed(&mut self, key: &str) -> Result<()> {
        let previous = self.attempts.get(key).map_or(0, |entry| entry.0);
        self.attempts.insert(
            key.into(),
            (
                previous + 1,
                Instant::now()
                    + Duration::from_secs(if previous < 4 {
                        0
                    } else {
                        2u64.pow((previous - 4).min(9)).min(300)
                    }),
            ),
        );
        self.persist_attempts()
    }
    pub fn clear_attempts(&mut self, key: &str) -> Result<()> {
        self.attempts.remove(key);
        self.persist_attempts()
    }
    fn persist_attempts(&self) -> Result<()> {
        let now = Instant::now();
        let epoch = chrono::Utc::now().timestamp();
        let saved: HashMap<_, _> = self
            .attempts
            .iter()
            .map(|(key, (count, deadline))| {
                (
                    key,
                    (
                        *count,
                        epoch
                            + deadline
                                .saturating_duration_since(now)
                                .as_millis()
                                .div_ceil(1000) as i64,
                    ),
                )
            })
            .collect();
        let path = self.root.join(".native-vault-attempts.json");
        crate::native_backups::safe_dir(&path)?;
        let temporary = self
            .root
            .join(format!(".verification-{}.tmp", uuid::Uuid::new_v4()));
        crypto::write_new(
            &temporary,
            &serde_json::to_vec(&saved).map_err(|_| CommandError::storage())?,
        )?;
        std::fs::rename(temporary, path).map_err(|_| CommandError::storage())
    }
    pub fn grant(&mut self, user: i64, envelope: &str, key: &[u8]) -> Value {
        let token = crypto::encoded(&crypto::random(32));
        self.grants.insert(
            user,
            Grant {
                token_hash: crypto::digest(&token),
                expires: Instant::now() + Duration::from_secs(1800),
                envelope: envelope.into(),
                key: Zeroizing::new(key.to_vec()),
            },
        );
        json!({"token":token,"expires_at":(chrono::Utc::now()+chrono::Duration::minutes(30)).to_rfc3339()})
    }
    pub fn access(&self, conn: &Connection, user: i64, token: &str) -> Result<&Grant> {
        let grant = self
            .grants
            .get(&user)
            .ok_or_else(CommandError::vault_locked)?;
        let envelope: Option<String> = conn
            .query_row(
                "SELECT wrapped_dek FROM vault_profiles WHERE user_id=?1",
                [user],
                |row| row.get(0),
            )
            .optional()?;
        if grant.expires <= Instant::now()
            || !crypto::equal(&crypto::digest(token), &grant.token_hash)
            || envelope.as_deref() != Some(&grant.envelope)
        {
            return Err(CommandError::vault_locked());
        }
        Ok(grant)
    }
}

pub fn create_session(path: &Path) -> Result<String> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let owner:Option<i64>=tx.query_row("SELECT u.id FROM users u JOIN memberships m ON m.user_id=u.id JOIN roles r ON r.id=m.role_id WHERE r.name='owner' AND u.is_active=1 ORDER BY u.id LIMIT 1",[],|r|r.get(0)).optional()?;
    let user = if let Some(user) = owner {
        user
    } else {
        if tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))? != 0 {
            return Err(CommandError::new(403, "没有可用的本机账户。"));
        }
        tx.execute(
            "INSERT INTO users(username,password_hash) VALUES(?1,'!')",
            [format!("pending-{}", uuid::Uuid::new_v4())],
        )?;
        let user = tx.last_insert_rowid();
        tx.execute("UPDATE users SET username='local-'||id WHERE id=?1", [user])?;
        tx.execute(
            "INSERT INTO memberships(user_id,role_id) SELECT ?1,id FROM roles WHERE name='owner'",
            [user],
        )?;
        user
    };
    // Migration 17 already retires historical credentials; new local sessions keep stable IDs.
    let token = crypto::encoded(&crypto::random(32));
    let mut mac =
        Hmac::<Sha256>::new_from_slice(token.as_bytes()).map_err(|_| CommandError::storage())?;
    mac.update(b"dba-workbench-csrf-v1");
    let csrf = hex::encode(mac.finalize().into_bytes());
    tx.execute(
        "DELETE FROM sessions WHERE datetime(expires_at)<=CURRENT_TIMESTAMP",
        [],
    )?;
    tx.execute("INSERT INTO sessions(user_id,token_hash,csrf_hash,expires_at,last_seen_at) VALUES(?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%S+00:00','now','+12 hours'),CURRENT_TIMESTAMP)",params![user,crypto::digest(&token),crypto::digest(&csrf)])?;
    tx.commit()?;
    Ok(token)
}

#[tauri::command]
pub async fn native_request(
    window: Caller,
    workspace: State<'_, Workspace>,
    runtime: State<'_, NativeRuntime>,
    path: String,
    method: String,
    body: Option<Value>,
    revision: Option<i64>,
    csrf_token: String,
    vault_token: String,
) -> Result<Value> {
    if workspace.native_session.is_none() {
        return Err(CommandError::new(404, "本机服务未启动。"));
    }
    if path.len() > 8192 || !path.starts_with("/api/") {
        return Err(crypto::error("本机请求路径无效。"));
    }
    let url = tauri::Url::parse(&format!("http://native.local{path}"))
        .map_err(|_| crypto::error("本机请求路径无效。"))?;
    let data = body.unwrap_or(Value::Null);
    if method == "POST" && url.path() == "/api/notifications/bind-test" {
        let prepared = desktop_db::write_user(
            window.clone(),
            &workspace,
            csrf_token.clone(),
            "notification-bind-lookup",
            "notification",
            None,
            move |conn, _| crate::notifications::prepare_binding(conn, &data, revision),
        )
        .await?;
        // Resolve over the network after releasing both the DB transaction and runtime mutex.
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            crate::notifications::resolve_binding(prepared)
        })
        .await
        .map_err(|_| CommandError::storage())??;
        return desktop_db::write_user(
            window,
            &workspace,
            csrf_token,
            "notification-bind-test",
            "notification",
            None,
            move |conn, _| crate::notifications::enqueue_binding(conn, resolved),
        )
        .await;
    }
    // Queue for runtime access before opening a database transaction. Waiting for
    // a service startup must never leave another request holding SQLite's writer.
    let mut state = runtime.0.clone().lock_owned().await;
    let read = method_is_read(&method);
    if !read && url.path().starts_with("/api/desktop/") {
        return desktop_db::external_user(window, &workspace, csrf_token, move |_| {
            crate::native_settings::request(&mut state, &url, &method, &data, revision)
        })
        .await;
    }
    let route = move |conn: &Connection, user: i64| {
        dispatch(
            conn,
            &mut state,
            user,
            &url,
            &method,
            &data,
            revision,
            &vault_token,
        )
    };
    // The native calls use the existing window-origin, session, CSRF and audit checks.
    if read {
        desktop_db::read_user(window, &workspace, true, route).await
    } else {
        desktop_db::write_user(
            window,
            &workspace,
            csrf_token,
            "native-request",
            "workspace",
            None,
            route,
        )
        .await
    }
}
fn method_is_read(method: &str) -> bool {
    matches!(method, "GET" | "HEAD")
}
pub(crate) fn dispatch(
    conn: &Connection,
    state: &mut RuntimeData,
    user: i64,
    url: &tauri::Url,
    method: &str,
    data: &Value,
    revision: Option<i64>,
    vault_token: &str,
) -> Result<Value> {
    match url.path() {
        path if path.starts_with("/api/notifications/") => {
            crate::notifications::request(conn, url, method, data, revision)
        }
        path if path.starts_with("/api/vault/") => {
            crate::native_vault::request(conn, state, user, url, method, data, vault_token)
        }
        "/api/auth/profile" => profile(conn, user, method, data, revision),
        path if path.starts_with("/api/desktop/") => {
            crate::native_settings::request(state, url, method, data, revision)
        }
        _ => crate::native_files::request(conn, state, user, url, method, data),
    }
}

fn profile(
    conn: &Connection,
    user: i64,
    method: &str,
    body: &Value,
    revision: Option<i64>,
) -> Result<Value> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if method == "PUT" {
        let name = crypto::text(body, "display_name")?.trim();
        if name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err(crypto::error(
                "显示名称最多 40 个字符，且不能包含控制字符。",
            ));
        }
        let role = body["work_role"].as_str().map(str::trim);
        let bio = body["bio"].as_str().map(str::trim);
        if role.is_some_and(|v| v.chars().count() > 40)
            || bio.is_some_and(|v| v.chars().count() > 500)
        {
            return Err(crypto::error("个人资料文字过长。"));
        }
        let specialties = body["specialties"]
            .as_array()
            .map(|list| -> Result<String> {
                if list.len() > 12 {
                    return Err(crypto::error("最多设置 12 项专长。"));
                }
                let mut seen = std::collections::HashSet::new();
                let mut result = Vec::new();
                for value in list {
                    let value = value
                        .as_str()
                        .ok_or_else(|| crypto::error("专业方向无效。"))?
                        .trim();
                    if value.chars().count() > 30 {
                        return Err(crypto::error("专长最多 30 个字符。"));
                    }
                    if !value.is_empty() && seen.insert(caseless::default_case_fold_str(value)) {
                        result.push(value);
                    }
                }
                serde_json::to_string(&result).map_err(|_| CommandError::storage())
            })
            .transpose()?;
        let avatar = if let Some(value) = body["avatar"].as_str() {
            let (header, bytes) = value
                .split_once(',')
                .ok_or_else(|| crypto::error("请选择 PNG、JPG 或 WebP 图片。"))?;
            if ![
                "data:image/png;base64",
                "data:image/jpeg;base64",
                "data:image/webp;base64",
            ]
            .contains(&header)
            {
                return Err(crypto::error("请选择 PNG、JPG 或 WebP 图片。"));
            }
            if bytes.len() > 7_000_000 {
                return Err(crypto::error("头像图片不能超过 5 MB。"));
            }
            let bytes = STANDARD
                .decode(bytes)
                .map_err(|_| crypto::error("图片无效。"))?;
            if bytes.len() > 5 * 1024 * 1024 {
                return Err(crypto::error("头像图片不能超过 5 MB。"));
            }
            let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .map_err(|_| crypto::error("图片无效。"))?;
            let (width, height) = reader
                .into_dimensions()
                .map_err(|_| crypto::error("图片无效。"))?;
            if u64::from(width) * u64::from(height) > 20_000_000 {
                return Err(crypto::error("头像图片不能超过 2000 万像素。"));
            }
            use image::ImageDecoder;
            let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .map_err(|_| crypto::error("图片无效。"))?;
            let expected = match header {
                "data:image/png;base64" => image::ImageFormat::Png,
                "data:image/jpeg;base64" => image::ImageFormat::Jpeg,
                _ => image::ImageFormat::WebP,
            };
            if reader.format() != Some(expected) {
                return Err(crypto::error("头像图片格式与声明不一致。"));
            }
            let mut decoder = reader
                .into_decoder()
                .map_err(|_| crypto::error("图片无效。"))?;
            let orientation = decoder
                .orientation()
                .map_err(|_| crypto::error("图片无效。"))?;
            let mut image = image::DynamicImage::from_decoder(decoder)
                .map_err(|_| crypto::error("无法读取这张图片。"))?;
            image.apply_orientation(orientation);
            let image = image.resize_to_fill(192, 192, image::imageops::FilterType::Lanczos3);
            let mut output = std::io::Cursor::new(Vec::new());
            image
                .write_to(&mut output, image::ImageFormat::Png)
                .map_err(|_| crypto::error("无法处理头像。"))?;
            Some(output.into_inner())
        } else {
            None
        };
        let revision =
            revision.ok_or_else(|| CommandError::new(428, "缺少记录版本，请刷新后重试。"))?;
        desktop_db::expected_revision(revision)?;
        if conn.execute("UPDATE users SET display_name=?1,avatar_png=?2,profile_revision=profile_revision+1,work_role=COALESCE(?3,work_role),specialties=COALESCE(?4,specialties),bio=COALESCE(?5,bio) WHERE id=?6 AND profile_revision=?7 AND is_active=1",params![name,avatar,role,specialties,bio,user,revision])?!=1{return Err(CommandError::new(409,"个人资料已更新，请重新读取。"));}
    } else if method != "GET" {
        return Err(CommandError::new(405, "不支持此操作。"));
    }
    conn.query_row("SELECT display_name,avatar_png,profile_revision,work_role,specialties,bio FROM users WHERE id=?1 AND is_active=1",[user],|row|{
        let avatar:Option<Vec<u8>>=row.get(1)?;let specialties:String=row.get(4)?;
        Ok(json!({"display_name":row.get::<_,String>(0)?,"avatar":avatar.map(|v|format!("data:image/png;base64,{}",STANDARD.encode(v))),"revision":row.get::<_,i64>(2)?,"work_role":row.get::<_,String>(3)?,"specialties":serde_json::from_str::<Value>(&specialties).unwrap_or(json!([])),"bio":row.get::<_,String>(5)?}))
    }).map_err(Into::into)
}
