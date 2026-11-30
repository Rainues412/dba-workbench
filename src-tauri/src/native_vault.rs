use crate::{
    desktop_db::{query_rows, CommandError, Result},
    native_backups as backups, native_crypto as crypto,
    native_runtime::{RuntimeData, Ticket},
    native_windows as windows,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

fn query(url: &tauri::Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}
fn verified(
    conn: &Connection,
    state: &mut RuntimeData,
    user: i64,
    body: &Value,
) -> Result<(Value, Zeroizing<Vec<u8>>, Zeroizing<Vec<u8>>)> {
    let identifier = format!("vault-unlock:{user}");
    state.limit(&identifier)?;
    let profile = backups::profile(conn, user)?;
    let key = Zeroizing::new(crypto::decoded(crypto::text(body, "wrapping_key")?)?);
    match crypto::decrypt_profile(&profile, &key, user) {
        Ok(dek) => {
            state.clear_attempts(&identifier)?;
            Ok((profile, key, dek))
        }
        Err(error) => {
            state.failed(&identifier)?;
            Err(error)
        }
    }
}
fn questions(conn: &Connection, user: i64) -> Result<Vec<Value>> {
    Ok(query_rows(conn,"SELECT question,answer_hash FROM vault_recovery_questions WHERE user_id=?1 ORDER BY position",[user])?)
}
fn insert_questions(conn: &Connection, user: i64, body: &Value) -> Result<()> {
    let questions = body["questions"]
        .as_array()
        .ok_or_else(|| crypto::error("请设置 1–3 道密保问题。"))?;
    if !(1..=3).contains(&questions.len()) {
        return Err(crypto::error("请设置 1–3 道密保问题。"));
    }
    let mut seen = HashSet::new();
    for (index, item) in questions.iter().enumerate() {
        let question = crypto::text(item, "question")?.trim();
        let answer = crypto::text(item, "answer")?.trim();
        if question.is_empty()
            || question.chars().count() > 120
            || answer.is_empty()
            || answer.chars().count() > 256
            || !seen.insert(caseless::default_case_fold_str(question))
        {
            return Err(crypto::error("请填写不同的密保问题和有效答案。"));
        }
        conn.execute("INSERT INTO vault_recovery_questions(user_id,position,question,answer_hash) VALUES(?1,?2,?3,?4)",params![user,index+1,question,crypto::hash_answer(answer)?])?;
    }
    Ok(())
}
pub fn validate_item(item: &Value, user: i64) -> Result<()> {
    let key = crypto::text(item, "item_key")?;
    if !(16..=80).contains(&key.len())
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || item["envelope_version"].as_i64().unwrap_or(1) != 1
        || crypto::text(item, "aad")? != format!("dba-vault:item:{user}:{key}:v1")
    {
        return Err(crypto::error("Invalid vault item envelope"));
    }
    let nonce = crypto::decoded(crypto::text(item, "nonce")?)?;
    let ciphertext = crypto::text(item, "ciphertext")?;
    if nonce.len() != 12
        || !(16..=131072).contains(&ciphertext.len())
        || crypto::decoded(ciphertext)?.len() < 16
    {
        return Err(crypto::error("Invalid vault item envelope"));
    }
    Ok(())
}
fn insert_item(conn: &Connection, user: i64, item: &Value) -> Result<i64> {
    validate_item(item, user)?;
    conn.execute("INSERT INTO vault_items(user_id,item_key,envelope_version,ciphertext,nonce,aad) VALUES(?1,?2,1,?3,?4,?5)",params![user,crypto::text(item,"item_key")?,crypto::text(item,"ciphertext")?,crypto::text(item,"nonce")?,crypto::text(item,"aad")?])
        .map_err(|_|CommandError::new(409,"Vault item key or nonce already exists"))?;
    Ok(conn.last_insert_rowid())
}
fn replace_password(
    conn: &Connection,
    state: &mut RuntimeData,
    user: i64,
    profile: &Value,
    dek: &[u8],
    password: &str,
) -> Result<Value> {
    let next = crypto::rewrap(profile, dek, password, user)?;
    if conn.execute("UPDATE vault_profiles SET kdf_salt=?1,wrapped_dek=?2,wrapped_dek_nonce=?3,updated_at=CURRENT_TIMESTAMP WHERE user_id=?4 AND wrapped_dek=?5",params![crypto::text(&next,"kdf_salt")?,crypto::text(&next,"wrapped_dek")?,crypto::text(&next,"wrapped_dek_nonce")?,user,crypto::text(profile,"wrapped_dek")?])?!=1{return Err(CommandError::new(409,"保险箱已更新，请重新操作。"));}
    let _ = windows::delete_credential(&state.db, user);
    state.grants.remove(&user);
    state.blocked.insert(user);
    Ok(Value::Null)
}
pub fn request(
    conn: &Connection,
    state: &mut RuntimeData,
    user: i64,
    url: &tauri::Url,
    method: &str,
    body: &Value,
    token: &str,
) -> Result<Value> {
    let route = url.path().trim_start_matches("/api/vault/");
    match (method, route) {
        ("GET", "profile") => {
            let profile = backups::profile(conn, user).ok();
            let questions_set = !questions(conn, user)?.is_empty();
            Ok(
                json!({"initialized":profile.is_some(),"profile":profile,"questions_set":questions_set}),
            )
        }
        ("GET", "recovery-public-key") => crypto::public_key(&state.root),
        ("POST", "profile") => {
            if body["envelope_version"].as_i64().unwrap_or(1) != 1 || body["kdf_name"] != "argon2id"
            {
                return Err(crypto::error("Unsupported vault profile"));
            }
            let memory = body["kdf_memory_kib"].as_i64().unwrap_or(65536);
            let iterations = body["kdf_iterations"].as_i64().unwrap_or(3);
            let parallel = body["kdf_parallelism"].as_i64().unwrap_or(1);
            if !(65536..=262144).contains(&memory)
                || !(3..=12).contains(&iterations)
                || !(1..=4).contains(&parallel)
            {
                return Err(crypto::error("Invalid Argon2id parameters"));
            }
            for (name, length) in [
                ("kdf_salt", 16),
                ("wrapped_dek_nonce", 12),
                ("wrapped_dek", 48),
                ("recovery_wrapped_dek", 384),
            ] {
                if crypto::decoded(crypto::text(body, name)?)?.len() != length {
                    return Err(crypto::error("Invalid vault profile envelope"));
                }
            }
            if body["recovery_key_id"] != crypto::public_key(&state.root)?["key_id"] {
                return Err(CommandError::new(
                    409,
                    "Recovery key changed; refresh and retry",
                ));
            }
            conn.execute("INSERT INTO vault_profiles(user_id,envelope_version,kdf_name,kdf_salt,kdf_memory_kib,kdf_iterations,kdf_parallelism,wrapped_dek,wrapped_dek_nonce,recovery_wrapped_dek,recovery_key_id) VALUES(?1,1,'argon2id',?2,?3,?4,?5,?6,?7,?8,?9)",params![user,crypto::text(body,"kdf_salt")?,memory,iterations,parallel,crypto::text(body,"wrapped_dek")?,crypto::text(body,"wrapped_dek_nonce")?,crypto::text(body,"recovery_wrapped_dek")?,crypto::text(body,"recovery_key_id")?]).map_err(|_|CommandError::new(409,"Vault is already initialized"))?;
            insert_questions(conn, user, body)?;
            backups::profile(conn, user)
        }
        ("POST", "unlock") => {
            let (profile, key, dek) = verified(conn, state, user, body)?;
            // Unlock remains available if a backup directory is temporarily offline.
            let _ = backups::prepare_key(conn, &state.root, user, &profile, &dek);
            state.blocked.remove(&user);
            Ok(state.grant(user, crypto::text(&profile, "wrapped_dek")?, &key))
        }
        ("DELETE", "unlock") => {
            if query(url, "block_auto_unlock").as_deref() != Some("false") {
                state.blocked.insert(user);
            }
            if state.access(conn, user, token).is_ok() {
                state.grants.remove(&user);
            }
            Ok(Value::Null)
        }
        ("POST", "unlock/renew") => {
            state.access(conn, user, token)?;
            state.grants.get_mut(&user).unwrap().expires =
                Instant::now() + Duration::from_secs(1800);
            Ok(
                json!({"expires_at":(chrono::Utc::now()+chrono::Duration::minutes(30)).to_rfc3339()}),
            )
        }
        ("GET", "auto-unlock") => {
            let enabled = if let Ok(profile) = backups::profile(conn, user) {
                windows::credential(&state.db, user, crypto::text(&profile, "wrapped_dek")?)?
                    .is_some()
            } else {
                false
            };
            Ok(json!({"available":true,"enabled":enabled}))
        }
        ("PUT", "auto-unlock") => {
            let enabled = body["enabled"]
                .as_bool()
                .ok_or_else(|| crypto::error("Invalid auto-unlock setting"))?;
            if enabled {
                let grant = state.access(conn, user, token)?;
                windows::save_credential(&state.db, user, &grant.envelope, &grant.key)?;
            } else {
                windows::delete_credential(&state.db, user)?;
            }
            Ok(json!({"available":true,"enabled":enabled}))
        }
        ("POST", "auto-unlock") => {
            if state.blocked.contains(&user) {
                return Ok(Value::Null);
            }
            let Ok(profile) = backups::profile(conn, user) else {
                return Ok(Value::Null);
            };
            let Some(key) =
                windows::credential(&state.db, user, crypto::text(&profile, "wrapped_dek")?)?
            else {
                return Ok(Value::Null);
            };
            let Ok(dek) = crypto::decrypt_profile(&profile, &key, user) else {
                return Ok(Value::Null);
            };
            let _ = backups::prepare_key(conn, &state.root, user, &profile, &dek);
            let mut grant = state.grant(user, crypto::text(&profile, "wrapped_dek")?, &key);
            grant["data_key"] = json!(crypto::encoded(&dek));
            Ok(grant)
        }
        ("GET", "diagnostics") => Ok(
            json!({"database_path":state.db,"recovery_executable":std::env::current_exe().ok(),"credential_count":conn.query_row("SELECT COUNT(*) FROM vault_items WHERE user_id=?1",[user],|r|r.get::<_,i64>(0))?}),
        ),
        ("GET", "recovery/questions") => Ok(
            json!({"questions":questions(conn,user)?.iter().map(|q|q["question"].clone()).collect::<Vec<_>>()}),
        ),
        ("POST", "recovery/questions") => {
            state.access(conn, user, token)?;
            if !questions(conn, user)?.is_empty() {
                return Err(CommandError::new(409, "密保问题已设置。"));
            }
            insert_questions(conn, user, body)?;
            Ok(Value::Null)
        }
        ("POST", "recovery/verify") => {
            let identifier = format!("vault-recovery:{user}");
            state.limit(&identifier)?;
            let questions = questions(conn, user)?;
            if questions.is_empty() {
                return Err(CommandError::new(
                    404,
                    "保险箱尚未设置密保问题，请使用离线恢复。",
                ));
            }
            let answers = body["answers"]
                .as_array()
                .ok_or_else(|| crypto::error("Invalid answers"))?;
            let mut matches = answers.len() == questions.len();
            for (index, question) in questions.iter().enumerate() {
                matches &= crypto::verify_answer(
                    answers
                        .get(index)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim(),
                    crypto::text(question, "answer_hash")?,
                );
            }
            if !matches {
                state.failed(&identifier)?;
                state.tickets.remove(&user);
                return Err(CommandError::new(401, "密保答案有误，请检查后重试。"));
            }
            state.clear_attempts(&identifier)?;
            let ticket = crypto::encoded(&crypto::random(32));
            let profile = backups::profile(conn, user)?;
            state.tickets.insert(
                user,
                Ticket {
                    token_hash: crypto::digest(&ticket),
                    expires: Instant::now() + Duration::from_secs(300),
                    envelope: crypto::text(&profile, "wrapped_dek")?.into(),
                },
            );
            Ok(json!({"ticket":ticket}))
        }
        ("PUT", "recovery/reset") => {
            let ticket = state
                .tickets
                .remove(&user)
                .ok_or_else(|| CommandError::new(403, "密保验证已过期，请重新回答问题。"))?;
            if ticket.expires <= Instant::now()
                || !crypto::equal(
                    &ticket.token_hash,
                    &crypto::digest(crypto::text(body, "ticket")?),
                )
            {
                return Err(CommandError::new(403, "密保验证已过期，请重新回答问题。"));
            }
            let profile = backups::profile(conn, user)?;
            if profile["wrapped_dek"] != ticket.envelope {
                return Err(CommandError::new(409, "保险箱已更新，请重新验证密保问题。"));
            }
            let dek =
                crypto::recover(&state.root, crypto::text(&profile, "recovery_wrapped_dek")?)?;
            replace_password(
                conn,
                state,
                user,
                &profile,
                &dek,
                crypto::text(body, "new_master_password")?,
            )
        }
        ("PUT", "profile/password") => {
            let identifier = format!("vault-password:{user}");
            state.limit(&identifier)?;
            let profile = backups::profile(conn, user)?;
            let key = crypto::derive(crypto::text(body, "current_master_password")?, &profile)?;
            let dek = match crypto::decrypt_profile(&profile, &key, user) {
                Ok(dek) => dek,
                Err(error) => {
                    state.failed(&identifier)?;
                    return Err(error);
                }
            };
            state.clear_attempts(&identifier)?;
            replace_password(
                conn,
                state,
                user,
                &profile,
                &dek,
                crypto::text(body, "new_master_password")?,
            )
        }
        ("POST", "recovery/confirm") => {
            state.access(conn, user, token)?;
            conn.execute("UPDATE vault_profiles SET recovery_confirmed_at=CURRENT_TIMESTAMP,updated_at=CURRENT_TIMESTAMP WHERE user_id=?1",[user])?;
            Ok(json!({"confirmed":true}))
        }
        ("GET", "items") => {
            state.access(conn, user, token)?;
            let page = query(url, "page")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(1)
                .max(1);
            let size = query(url, "page_size")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(100)
                .clamp(1, 200);
            let total: i64 = conn.query_row(
                "SELECT COUNT(*) FROM vault_items WHERE user_id=?1",
                [user],
                |r| r.get(0),
            )?;
            let pages = (total + size - 1) / size;
            let items=query_rows(conn,"SELECT id,item_key,envelope_version,ciphertext,nonce,aad,revision,created_at,updated_at FROM vault_items WHERE user_id=?1 ORDER BY updated_at DESC,id DESC LIMIT ?2 OFFSET ?3",params![user,size,page.saturating_sub(1).saturating_mul(size)])?;
            Ok(
                json!({"total":total,"items":items,"page":page,"page_size":size,"pages":pages,"has_next":page<pages,"has_previous":page>1&&pages>0}),
            )
        }
        ("POST", "items") => {
            state.access(conn, user, token)?;
            let id = insert_item(conn, user, body)?;
            Ok(
                query_rows(conn, "SELECT * FROM vault_items WHERE id=?1", [id])?
                    .pop()
                    .unwrap(),
            )
        }
        ("GET", "backup") => {
            state.access(conn, user, token)?;
            let mut document = backups::snapshot(conn, user)?;
            document["digest"] = json!(backups::digest(&document));
            Ok(document)
        }
        ("GET", "backups") => Ok(json!(backups::entries(conn, &state.root, user)?)),
        ("POST", "backups") => {
            Ok(json!({"filename":backups::save(conn,&state.root,user,"manual")?}))
        }
        ("POST", "backups/open-directory") => {
            let dir = if query(url, "kind").as_deref() == Some("key") {
                backups::key_dir(&state.root, user).join("portable")
            } else {
                backups::prepare_directory(conn, &state.root, user)?
            };
            backups::safe_dir(&dir)?;
            fs::create_dir_all(&dir).map_err(|_| CommandError::storage())?;
            windows::open(&dir.to_string_lossy())?;
            Ok(Value::Null)
        }
        ("POST", "backups/pick-file") => {
            state.access(conn, user, token)?;
            let is_key = query(url, "kind").as_deref() == Some("key");
            let selected = rfd::FileDialog::new()
                .set_title(if is_key {
                    "选择备份恢复密钥"
                } else {
                    "选择备份文件"
                })
                .add_filter(
                    if is_key {
                        "恢复密钥"
                    } else {
                        "加密备份"
                    },
                    if is_key {
                        &["key", "txt"][..]
                    } else {
                        &["age", "json"][..]
                    },
                )
                .pick_file();
            let Some(path) = selected else {
                return Ok(Value::Null);
            };
            state.access(conn, user, token)?;
            let bytes = backups::read_bounded(&path, if is_key { 4096 } else { 64 * 1024 * 1024 })?;
            let text = String::from_utf8(bytes)
                .map_err(|_| crypto::error("请选择工作台生成的备份或密钥。"))?;
            if is_key {
                let values: Vec<_> = text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                    .collect();
                if values.len() != 1 || !values[0].starts_with("AGE-SECRET-KEY-1") {
                    return Err(crypto::error("请选择有效的备份恢复密钥。"));
                }
            } else if !text.starts_with("-----BEGIN AGE ENCRYPTED FILE-----") {
                let value: Value =
                    serde_json::from_str(&text).map_err(|_| crypto::error("备份格式无效。"))?;
                if ![
                    "dba-vault-backup-v1",
                    "dba-vault-backup-v2",
                    backups::FORMAT,
                ]
                .contains(&value["format"].as_str().unwrap_or(""))
                {
                    return Err(crypto::error("备份格式无效。"));
                }
            }
            Ok(json!({"name":path.file_name().map(|v|v.to_string_lossy()),"path":path,"text":text}))
        }
        ("GET", "backup-settings") => backups::policy(conn, &state.root, user),
        ("PUT", "backup-settings") => {
            let current = backups::policy(conn, &state.root, user)?;
            let interval = body["interval_hours"]
                .as_i64()
                .unwrap_or(current["interval_hours"].as_i64().unwrap_or(24));
            let retention = body["retention"]
                .as_i64()
                .unwrap_or(current["retention"].as_i64().unwrap_or(10));
            if ![0, 6, 12, 24, 48, 168].contains(&interval)
                || ![3, 5, 10, 15, 20, 30, 50].contains(&retention)
            {
                return Err(crypto::error("Invalid backup settings"));
            }
            conn.execute("INSERT INTO vault_backup_settings(user_id,interval_hours,retention) VALUES(?1,?2,?3) ON CONFLICT(user_id) DO UPDATE SET interval_hours=excluded.interval_hours,retention=excluded.retention",params![user,interval,retention])?;
            backups::policy(conn, &state.root, user)
        }
        ("POST", "backup-settings/prepare") => {
            let (profile, _, dek) = verified(conn, state, user, body)?;
            backups::prepare_key(conn, &state.root, user, &profile, &dek)?;
            Ok(Value::Null)
        }
        ("POST", "backup/verify-master") => {
            state.access(conn, user, token)?;
            verified(conn, state, user, body)?;
            Ok(Value::Null)
        }
        ("POST", "backup/key") => {
            state.access(conn, user, token)?;
            let (profile, _, _) = verified(conn, state, user, body)?;
            let key = backups::key(conn, user, crypto::text(&profile, "recovery_wrapped_dek")?)?
                .ok_or_else(|| {
                    CommandError::new(
                        404,
                        "本机没有匹配的备份恢复密钥，请通过「导入」选择密钥文件。",
                    )
                })?;
            let recipient = crypto::text(&key, "recipient")?;
            let identity = Zeroizing::new(backups::identity(&state.root, user, recipient)?);
            if query(url, "export").as_deref() == Some("true") {
                conn.execute(
                    "UPDATE vault_backup_keys SET exported=1 WHERE user_id=?1 AND recipient=?2",
                    params![user, recipient],
                )?;
            }
            Ok(json!({"identity":identity.as_str()}))
        }
        ("POST", "backup/restore") => {
            state.access(conn, user, token)?;
            let (profile, _, dek) = verified(conn, state, user, body)?;
            if body["confirm"] != "RESTORE" {
                return Err(crypto::error("Restore confirmation is required"));
            }
            let items = body["items"]
                .as_array()
                .ok_or_else(|| crypto::error("备份条目格式无效。"))?;
            let mut keys = HashSet::new();
            let mut nonces = HashSet::new();
            for item in items {
                validate_item(item, user)?;
                if !keys.insert(crypto::text(item, "item_key")?)
                    || !nonces.insert(crypto::text(item, "nonce")?)
                {
                    return Err(crypto::error("备份中有重复条目或重复密文 nonce。"));
                }
            }
            backups::prepare_key(conn, &state.root, user, &profile, &dek)?;
            let snapshot = backups::snapshot(conn, user)?;
            if crypto::text(body, "expected_digest")? != backups::digest(&snapshot) {
                return Err(CommandError::new(
                    409,
                    "密码库在校验后发生了变化，请重新校验备份。",
                ));
            }
            let safety = if !snapshot["items"].as_array().unwrap().is_empty() {
                Some(backups::save(conn, &state.root, user, "safety")?)
            } else {
                None
            };
            conn.execute("DELETE FROM vault_items WHERE user_id=?1", [user])?;
            for item in items {
                insert_item(conn, user, item)?;
            }
            conn.execute(
                "INSERT INTO vault_backup_checks(user_id,digest,item_count) VALUES(?1,?2,?3)",
                params![
                    user,
                    backups::digest(&backups::snapshot(conn, user)?),
                    items.len()
                ],
            )?;
            state.grants.remove(&user);
            state.blocked.insert(user);
            Ok(json!({"restored":true,"item_count":items.len(),"safety_backup":safety}))
        }
        ("GET", "legacy/status") => Ok(
            json!({"backend_entries":conn.query_row("SELECT COUNT(*) FROM passwords",[],|r|r.get::<_,i64>(0))?,"backend_key_available":state.root.join(".workspace_secret").is_file()}),
        ),
        ("POST", "legacy/export") => {
            state.access(conn, user, token)?;
            let mut items=query_rows(conn,"SELECT id AS legacy_id,site_name AS site,site_url AS url,username,password_enc,category,notes,is_favorite AS favorite FROM passwords ORDER BY id",[])?;
            let key = Zeroizing::new(
                fs::read_to_string(state.root.join(".workspace_secret"))
                    .map_err(|_| CommandError::new(409, "Legacy vault key is unavailable"))?,
            );
            let fernet = fernet::Fernet::new(key.trim())
                .ok_or_else(|| CommandError::new(409, "Legacy vault key is invalid"))?;
            for item in &mut items {
                let ciphertext = item["password_enc"].as_str().unwrap_or("");
                let password = if ciphertext.is_empty() {
                    String::new()
                } else {
                    String::from_utf8(fernet.decrypt(ciphertext).map_err(|_| {
                        CommandError::new(409, "Legacy vault entry cannot be decrypted")
                    })?)
                    .map_err(|_| crypto::error("Invalid legacy entry"))?
                };
                item["password"] = json!(password);
                item["favorite"] = json!(item["favorite"].as_i64().unwrap_or(0) != 0);
                item.as_object_mut().unwrap().remove("password_enc");
            }
            Ok(json!({"items":items}))
        }
        ("POST", "legacy/complete") => {
            state.access(conn, user, token)?;
            let ids = conn
                .prepare("SELECT id FROM passwords ORDER BY id")?
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if body["expected_source_count"].as_u64() != Some(ids.len() as u64) {
                return Err(CommandError::new(
                    409,
                    "Legacy migration counts do not match",
                ));
            }
            for id in &ids {
                if !conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM vault_items WHERE user_id=?1 AND item_key=?2)",
                    params![user, format!("legacy_server_{id:08}")],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(CommandError::new(
                        409,
                        "Legacy migration counts do not match",
                    ));
                }
            }
            conn.execute("INSERT OR IGNORE INTO legacy_password_backups(id,site_name,site_url,username,password_enc,category,notes,is_favorite,created_at,updated_at) SELECT id,site_name,site_url,username,password_enc,category,notes,is_favorite,created_at,updated_at FROM passwords",[])?;
            conn.execute("DELETE FROM passwords", [])?;
            Ok(json!({"migrated":ids.len(),"backup_preserved":true}))
        }
        _ if route.starts_with("items/") => {
            state.access(conn, user, token)?;
            let id = route[6..]
                .parse::<i64>()
                .map_err(|_| crypto::error("Invalid item id"))?;
            let revision = if method == "DELETE" {
                query(url, "revision").and_then(|v| v.parse().ok())
            } else {
                body["revision"].as_i64()
            }
            .ok_or_else(|| CommandError::new(428, "revision is required"))?;
            if method == "DELETE" {
                if conn.execute(
                    "DELETE FROM vault_items WHERE id=?1 AND user_id=?2 AND revision=?3",
                    params![id, user, revision],
                )? != 1
                {
                    return Err(CommandError::new(409, "Vault item conflict or not found"));
                }
                return Ok(json!({"ok":true}));
            }
            if method != "PUT" {
                return Err(CommandError::new(405, "Method not allowed"));
            }
            validate_item(body, user)?;
            let affected=conn.execute("UPDATE vault_items SET ciphertext=?1,nonce=?2,aad=?3,revision=revision+1,updated_at=CURRENT_TIMESTAMP WHERE id=?4 AND user_id=?5 AND item_key=?6 AND revision=?7",params![crypto::text(body,"ciphertext")?,crypto::text(body,"nonce")?,crypto::text(body,"aad")?,id,user,crypto::text(body,"item_key")?,revision]).map_err(|_|CommandError::new(409,"Vault nonce was already used"))?;
            if affected != 1 {
                return Err(CommandError::new(409, "Vault item conflict"));
            }
            Ok(query_rows(
                conn,
                "SELECT * FROM vault_items WHERE id=?1 AND user_id=?2",
                params![id, user],
            )?
            .pop()
            .unwrap())
        }
        _ if route.starts_with("backups/") => {
            let filename = percent_decoded(&route[8..]);
            backups::prepare_directory(conn, &state.root, user)?;
            match method {
                "GET" => {
                    state.access(conn, user, token)?;
                    backups::read(&state.root, &filename)
                }
                "PATCH" => Ok(
                    json!({"filename":backups::rename(conn,&state.root,user,&filename,crypto::text(body,"display_name")?)?}),
                ),
                "DELETE" => {
                    fs::remove_file(backups::existing(&state.root, &filename)?)
                        .map_err(|_| CommandError::storage())?;
                    Ok(json!({"replacement":backups::scheduled(conn,&state.root,user,true)?}))
                }
                _ => Err(CommandError::new(405, "Method not allowed")),
            }
        }
        _ => Err(CommandError::new(404, "Unknown vault endpoint")),
    }
}
fn percent_decoded(value: &str) -> String {
    // URL query decoding is reused to decode a single path segment without accepting separators.
    tauri::Url::parse(&format!("http://local/?v={}", value.replace('+', "%2B")))
        .ok()
        .and_then(|u| u.query_pairs().next().map(|(_, v)| v.into_owned()))
        .unwrap_or_default()
}
