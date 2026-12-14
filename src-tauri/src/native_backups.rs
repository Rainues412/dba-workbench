use crate::{
    desktop_db::{query_rows, CommandError, Result},
    native_crypto as crypto, native_windows as windows,
};
use age::secrecy::ExposeSecret;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
};
pub const FORMAT: &str = "dba-vault-backup-v3";
pub const PROFILE:&str="envelope_version,kdf_name,kdf_salt,kdf_memory_kib,kdf_iterations,kdf_parallelism,wrapped_dek,wrapped_dek_nonce,recovery_wrapped_dek,recovery_key_id,recovery_confirmed_at,created_at,updated_at";
pub fn profile(conn: &Connection, user: i64) -> Result<Value> {
    optional_profile(conn, user)?.ok_or_else(|| CommandError::new(404, "请先创建密码保险箱。"))
}

pub fn optional_profile(conn: &Connection, user: i64) -> Result<Option<Value>> {
    Ok(query_rows(
        conn,
        &format!("SELECT {PROFILE} FROM vault_profiles WHERE user_id=?1"),
        [user],
    )?
    .pop())
}
pub fn snapshot(conn: &Connection, user: i64) -> Result<Value> {
    let profile = profile(conn, user)?;
    let items=query_rows(conn,"SELECT item_key,envelope_version,ciphertext,nonce,aad,revision,created_at,updated_at FROM vault_items WHERE user_id=?1 ORDER BY id",[user])?;
    Ok(json!({"format":"dba-vault-backup-v1","profile":profile,"items":items}))
}
pub fn canonical(document: &Value) -> Vec<u8> {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Array(values) => Value::Array(values.iter().map(sorted).collect()),
            Value::Object(values) => {
                let ordered: std::collections::BTreeMap<_, _> = values
                    .iter()
                    .map(|(key, value)| (key.clone(), sorted(value)))
                    .collect();
                Value::Object(ordered.into_iter().collect())
            }
            value => value.clone(),
        }
    }
    serde_json::to_vec(&sorted(document)).expect("JSON values serialize")
}
pub fn digest(document: &Value) -> String {
    crypto::digest(canonical(document))
}
pub fn safe_dir(path: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    for ancestor in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(ancestor) {
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(CommandError::new(403, "目录不能重定向到其他位置。"));
            }
        }
    }
    Ok(())
}
pub fn root(data: &Path) -> PathBuf {
    if data.file_name().is_some_and(|name| name == "server") && data.join("backend").is_dir() {
        data.parent().unwrap().join("backups")
    } else {
        data.join("backups")
    }
}
pub fn key_dir(data: &Path, user: i64) -> PathBuf {
    data.join("vault-backup-keys").join(user.to_string())
}
pub fn key(conn: &Connection, user: i64, envelope: &str) -> Result<Option<Value>> {
    Ok(query_rows(conn,"SELECT recipient,wrapped_dek,exported FROM vault_backup_keys WHERE user_id=?1 AND vault_identity=?2",params![user,crypto::digest(envelope)])?.pop())
}
fn identity_path(data: &Path, user: i64, recipient: &str) -> PathBuf {
    key_dir(data, user).join(format!("{}.dpapi", crypto::digest(recipient)))
}
pub fn identity(data: &Path, user: i64, recipient: &str) -> Result<String> {
    let path = identity_path(data, user, recipient);
    safe_dir(&path)?;
    let bytes = fs::read(path).map_err(|_| {
        CommandError::new(
            404,
            "无法读取本机备份恢复密钥，请通过「导入」选择密钥文件。",
        )
    })?;
    String::from_utf8(windows::dpapi(&bytes, false)?.to_vec()).map_err(|_| CommandError::storage())
}
pub fn ensure_portable(data: &Path, user: i64, recipient: &str) -> Result<()> {
    let dir = key_dir(data, user).join("portable");
    safe_dir(&dir)?;
    fs::create_dir_all(&dir).map_err(|_| CommandError::storage())?;
    let file = dir.join(format!("{}.key", crypto::digest(recipient)));
    if file.exists() {
        safe_dir(&file)?;
        return Ok(());
    }
    let private = zeroize::Zeroizing::new(identity(data, user, recipient)?);
    let parsed =
        age::x25519::Identity::from_str(private.trim()).map_err(|_| CommandError::storage())?;
    if parsed.to_public().to_string() != recipient {
        return Err(CommandError::new(409, "备份恢复密钥不匹配。"));
    }
    windows::private_file(&file, format!("{}\n", private.trim()).as_bytes())
}
fn encrypt(bytes: &[u8], recipient: &str, armor: bool) -> Result<Vec<u8>> {
    let recipient = age::x25519::Recipient::from_str(recipient)
        .map_err(|_| crypto::error("备份接收密钥无效。"))?;
    let recipients = [recipient];
    let encryptor =
        age::Encryptor::with_recipients(recipients.iter().map(|r| r as &dyn age::Recipient))
            .map_err(|_| CommandError::storage())?;
    let mut encrypted = Vec::new();
    if armor {
        let writer =
            age::armor::ArmoredWriter::wrap_output(&mut encrypted, age::armor::Format::AsciiArmor)
                .map_err(|_| CommandError::storage())?;
        let mut writer = encryptor
            .wrap_output(writer)
            .map_err(|_| CommandError::storage())?;
        writer
            .write_all(bytes)
            .map_err(|_| CommandError::storage())?;
        writer
            .finish()
            .and_then(|writer| writer.finish())
            .map_err(|_| CommandError::storage())?;
    } else {
        let mut writer = encryptor
            .wrap_output(&mut encrypted)
            .map_err(|_| CommandError::storage())?;
        writer
            .write_all(bytes)
            .and_then(|_| writer.finish())
            .map_err(|_| CommandError::storage())?;
    }
    Ok(encrypted)
}
pub fn prepare_key(
    conn: &Connection,
    data: &Path,
    user: i64,
    profile: &Value,
    dek: &[u8],
) -> Result<()> {
    let envelope = crypto::text(profile, "recovery_wrapped_dek")?;
    if key(conn, user, envelope)?.is_none() {
        let private = age::x25519::Identity::generate();
        let recipient = private.to_public().to_string();
        let path = identity_path(data, user, &recipient);
        safe_dir(&path)?;
        fs::create_dir_all(path.parent().unwrap()).map_err(|_| CommandError::storage())?;
        windows::private_file(
            &path,
            &windows::dpapi(private.to_string().expose_secret().as_bytes(), true)?,
        )?;
        let wrapped = crypto::encoded(&encrypt(dek, &recipient, false)?);
        conn.execute("INSERT INTO vault_backup_keys(user_id,vault_identity,recipient,wrapped_dek) VALUES(?1,?2,?3,?4) ON CONFLICT(user_id) DO UPDATE SET vault_identity=excluded.vault_identity,recipient=excluded.recipient,wrapped_dek=excluded.wrapped_dek,exported=0",params![user,crypto::digest(envelope),recipient,wrapped])?;
        conn.execute("UPDATE vault_backup_settings SET portable_seal=NULL,signing_key=NULL,vault_identity=NULL WHERE user_id=?1",[user])?;
    }
    let key = key(conn, user, envelope)?.ok_or_else(CommandError::storage)?;
    ensure_portable(data, user, crypto::text(&key, "recipient")?)
}
pub fn policy(conn: &Connection, data: &Path, user: i64) -> Result<Value> {
    let mut policy = query_rows(
        conn,
        "SELECT interval_hours,retention FROM vault_backup_settings WHERE user_id=?1",
        [user],
    )?
    .pop()
    .unwrap_or(json!({"interval_hours":24,"retention":10}));
    let key = match optional_profile(conn, user)? {
        Some(profile) => key(conn, user, crypto::text(&profile, "recovery_wrapped_dek")?)?,
        None => None,
    };
    policy["portable_ready"] = json!(key.is_some());
    policy["key_exported"] = json!(key
        .as_ref()
        .is_some_and(|key| key["exported"].as_i64() == Some(1)));
    policy["directory"] = json!(root(data));
    policy["key_directory"] = json!(key_dir(data, user).join("portable"));
    Ok(policy)
}
fn allowed_name(name: &str) -> bool {
    let extension = Path::new(name)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_lowercase();
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    !reserved
        && !name.is_empty()
        && name.chars().count() <= 160
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !name.ends_with([' ', '.'])
        && ["age", "json"].contains(&extension.as_str())
}
fn backup_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    if !allowed_name(name) || !path.is_file() || safe_dir(path).is_err() {
        return false;
    }
    if name.to_lowercase().ends_with(".age") {
        let mut header = [0u8; 34];
        return fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut header))
            .is_ok()
            && &header == b"-----BEGIN AGE ENCRYPTED FILE-----";
    }
    read_bounded(path, 64 * 1024 * 1024)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|value| {
            matches!(
                value["format"].as_str(),
                Some("dba-vault-backup-v1" | "dba-vault-backup-v2")
            )
        })
}
fn fallback_kind(name: &str) -> &'static str {
    if name.starts_with("auto-") {
        "auto"
    } else if name.starts_with("before-restore-") {
        "safety"
    } else {
        "manual"
    }
}
fn same_backup(left: &Path, right: &Path) -> Result<bool> {
    use std::io::BufRead;
    let open = |path: &Path| {
        fs::File::open(path)
            .map(std::io::BufReader::new)
            .map_err(|_| CommandError::storage())
    };
    let (mut a, mut b) = (open(left)?, open(right)?);
    loop {
        let x = a.fill_buf().map_err(|_| CommandError::storage())?;
        let y = b.fill_buf().map_err(|_| CommandError::storage())?;
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.is_empty() && y.is_empty());
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}
#[test]
fn unreadable_backups_are_never_equal() {
    let missing = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    assert!(same_backup(&missing, &missing).is_err());
}

pub fn prepare_directory(conn: &Connection, data: &Path, user: i64) -> Result<PathBuf> {
    let folder = root(data);
    safe_dir(&folder)?;
    fs::create_dir_all(&folder).map_err(|_| CommandError::storage())?;
    let bound: Option<i64> = conn
        .query_row(
            "SELECT user_id FROM vault_backup_root_layout WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if bound.is_some_and(|owner| owner != user) {
        return Err(CommandError::new(403, "备份目录已绑定其他保险箱。"));
    }
    if bound.is_none() {
        let owner:Option<i64>=conn.query_row("SELECT u.id FROM users u JOIN memberships m ON m.user_id=u.id JOIN roles r ON r.id=m.role_id WHERE r.name='owner' AND u.is_active=1 ORDER BY u.id LIMIT 1",[],|r|r.get(0)).optional()?;
        if owner != Some(user) {
            return Err(CommandError::new(403, "备份目录已绑定其他保险箱。"));
        }
        for previous in [
            folder.join(user.to_string()),
            data.join("vault-backups").join(user.to_string()),
        ] {
            safe_dir(&previous)?;
            if !previous.is_dir() {
                continue;
            }
            for item in fs::read_dir(&previous).map_err(|_| CommandError::storage())? {
                let item = item.map_err(|_| CommandError::storage())?;
                let path = item.path();
                let name = item.file_name().to_string_lossy().into_owned();
                if !backup_file(&path) {
                    continue;
                }
                safe_dir(&path)?;
                let mut destination = folder.join(&name);
                let mut suffix = 2;
                while destination.exists() {
                    if same_backup(&path, &destination)? {
                        break;
                    }
                    destination = folder.join(format!(
                        "{}-legacy-{suffix}.{}",
                        path.file_stem().unwrap().to_string_lossy(),
                        path.extension().unwrap().to_string_lossy()
                    ));
                    suffix += 1;
                }
                let kind: Option<String> = conn
                    .query_row(
                        "SELECT kind FROM vault_backup_file_kinds WHERE user_id=?1 AND file_id=?2",
                        params![user, windows::file_id(&path)?],
                        |r| r.get(0),
                    )
                    .optional()?;
                if !destination.exists() {
                    if previous == folder.join(user.to_string()) {
                        fs::rename(&path, &destination).map_err(|_| CommandError::storage())?;
                    } else {
                        fs::copy(&path, &destination).map_err(|_| CommandError::storage())?;
                    }
                }
                remember(
                    conn,
                    user,
                    &destination,
                    kind.as_deref().unwrap_or(fallback_kind(&name)),
                )?;
            }
        }
        conn.execute(
            "INSERT INTO vault_backup_root_layout(singleton,user_id) VALUES(1,?1)",
            [user],
        )?;
    }
    Ok(folder)
}
fn remember(conn: &Connection, user: i64, path: &Path, kind: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO vault_backup_file_kinds(user_id,file_id,kind) VALUES(?1,?2,?3)",
        params![user, windows::file_id(path)?, kind],
    )?;
    Ok(())
}
pub fn entries(conn: &Connection, data: &Path, user: i64) -> Result<Vec<Value>> {
    let folder = prepare_directory(conn, data, user)?;
    let mut result = Vec::new();
    for item in fs::read_dir(&folder).map_err(|_| CommandError::storage())? {
        let item = item.map_err(|_| CommandError::storage())?;
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        if !backup_file(&path) {
            continue;
        }
        safe_dir(&path)?;
        let metadata = item.metadata().map_err(|_| CommandError::storage())?;
        let kind: Option<String> = conn
            .query_row(
                "SELECT kind FROM vault_backup_file_kinds WHERE user_id=?1 AND file_id=?2",
                params![user, windows::file_id(&path)?],
                |r| r.get(0),
            )
            .optional()?;
        let created: chrono::DateTime<chrono::Utc> = metadata
            .modified()
            .map_err(|_| CommandError::storage())?
            .into();
        result.push(json!({"filename":name,"created_at":created.to_rfc3339(),"size":metadata.len(),"kind":kind.as_deref().unwrap_or(fallback_kind(&name))}));
    }
    result.sort_by(|a, b| {
        b["created_at"]
            .as_str()
            .cmp(&a["created_at"].as_str())
            .then(b["filename"].as_str().cmp(&a["filename"].as_str()))
    });
    Ok(result)
}
pub fn existing(data: &Path, name: &str) -> Result<PathBuf> {
    if !allowed_name(name) {
        return Err(CommandError::new(404, "找不到该备份文件。"));
    }
    let path = root(data).join(name);
    safe_dir(&path)?;
    if !backup_file(&path) {
        return Err(CommandError::new(404, "找不到该备份文件。"));
    }
    Ok(path)
}
pub fn read(data: &Path, name: &str) -> Result<Value> {
    let path = existing(data, name)?;
    let bytes = read_bounded(&path, 64 * 1024 * 1024)?;
    if name.to_lowercase().ends_with(".age") {
        let text = String::from_utf8(bytes).map_err(|_| crypto::error("备份文件已损坏。"))?;
        if !text.starts_with("-----BEGIN AGE ENCRYPTED FILE-----") {
            return Err(crypto::error("备份文件已损坏。"));
        }
        Ok(json!({"format":FORMAT,"encrypted":text}))
    } else {
        serde_json::from_slice(&bytes).map_err(|_| crypto::error("无法读取该备份文件。"))
    }
}
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| CommandError::new(404, "文件不存在。"))?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CommandError::storage())?;
    if bytes.len() as u64 > limit {
        return Err(crypto::error("文件过大。"));
    }
    Ok(bytes)
}
pub fn save(conn: &Connection, data: &Path, user: i64, kind: &str) -> Result<String> {
    let folder = prepare_directory(conn, data, user)?;
    let snapshot = snapshot(conn, user)?;
    let key = key(
        conn,
        user,
        crypto::text(&snapshot["profile"], "recovery_wrapped_dek")?,
    )?
    .ok_or_else(|| CommandError::new(409, "请先正常解锁密码库一次，工作台会自动准备备份密钥。"))?;
    ensure_portable(data, user, crypto::text(&key, "recipient")?)?;
    let document = json!({"format":FORMAT,"source_user_id":user,"wrapped_dek":key["wrapped_dek"],"items":snapshot["items"]});
    let encrypted = encrypt(
        &canonical(&document),
        crypto::text(&key, "recipient")?,
        true,
    )?;
    if encrypted.len() > 64 * 1024 * 1024 {
        return Err(crypto::error("备份文件不能超过 64 MiB。"));
    }
    let previous = entries(conn, data, user)?;
    let prefix = match kind {
        "auto" => "auto",
        "safety" => "before-restore",
        _ => "backup",
    };
    let name = format!(
        "{prefix}-{}-{}.age",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &crypto::digest(crypto::random(32))[..12]
    );
    let file = folder.join(&name);
    crypto::write_new(&file, &encrypted)?;
    remember(conn, user, &file, kind)?;
    let keep = if kind == "safety" {
        5
    } else {
        policy(conn, data, user)?["retention"]
            .as_u64()
            .unwrap_or(10) as usize
    };
    let mut count = 1;
    for entry in previous {
        let is_safety = entry["kind"].as_str() == Some("safety");
        if is_safety != (kind == "safety") {
            continue;
        }
        count += 1;
        if count > keep {
            let old = existing(data, entry["filename"].as_str().unwrap_or(""))?;
            fs::remove_file(old).map_err(|_| CommandError::new(503, "无法清理多余备份。"))?;
        }
    }
    Ok(name)
}
pub fn scheduled(
    conn: &Connection,
    data: &Path,
    user: i64,
    only_if_empty: bool,
) -> Result<Option<String>> {
    let interval = policy(conn, data, user)?["interval_hours"]
        .as_i64()
        .unwrap_or(24);
    if interval == 0 || profile(conn, user).is_err() {
        return Ok(None);
    }
    let entries = entries(conn, data, user)?;
    if only_if_empty && !entries.is_empty() {
        return Ok(None);
    }
    if let Some(entry) = entries.iter().find(|e| e["kind"] == "auto") {
        if let Ok(time) =
            chrono::DateTime::parse_from_rfc3339(entry["created_at"].as_str().unwrap_or(""))
        {
            if chrono::Utc::now().signed_duration_since(time).num_seconds() < interval * 3600 {
                return Ok(None);
            }
        }
    }
    let profile = profile(conn, user)?;
    if key(conn, user, crypto::text(&profile, "recovery_wrapped_dek")?)?.is_none() {
        return Ok(None);
    }
    Ok(Some(save(conn, data, user, "auto")?))
}
pub fn rename(
    conn: &Connection,
    data: &Path,
    user: i64,
    filename: &str,
    requested: &str,
) -> Result<String> {
    let source = existing(data, filename)?;
    let extension = source.extension().unwrap().to_string_lossy();
    let requested = requested.trim();
    let requested = if requested.to_lowercase().ends_with(&format!(".{extension}")) {
        &requested[..requested.len() - extension.len() - 1]
    } else {
        requested
    };
    let name = format!("{requested}.{extension}");
    if !allowed_name(&name) || requested.is_empty() {
        return Err(crypto::error("请输入有效的 Windows 文件名。"));
    }
    if name == filename {
        return Ok(name);
    }
    for entry in entries(conn, data, user)? {
        if entry["filename"].as_str().is_some_and(|n| {
            caseless::default_case_fold_str(n) == caseless::default_case_fold_str(&name)
        }) {
            return Err(CommandError::new(409, "已存在同名备份。"));
        }
    }
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM vault_backup_file_kinds WHERE user_id=?1 AND file_id=?2",
            params![user, windows::file_id(&source)?],
            |r| r.get(0),
        )
        .optional()?;
    remember(
        conn,
        user,
        &source,
        kind.as_deref().unwrap_or(fallback_kind(filename)),
    )?;
    // Hard-link publication refuses replacement; unlinking the old name preserves identity.
    fs::hard_link(&source, source.with_file_name(&name))
        .map_err(|_| CommandError::new(409, "无法保存备份名称。"))?;
    fs::remove_file(source).map_err(|_| CommandError::storage())?;
    Ok(name)
}
