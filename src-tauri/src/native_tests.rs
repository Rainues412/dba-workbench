use crate::{
    desktop_db::Result,
    migrations, native_backups as backups, native_crypto as crypto,
    native_runtime::{self, RuntimeData},
    native_windows as windows,
};
use rsa::{pkcs8::DecodePublicKey, Oaep, RsaPublicKey};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

struct Fixture {
    state: RuntimeData,
    home: PathBuf,
    keep: bool,
}
impl Fixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("native-contract-{}", uuid::Uuid::new_v4()));
        let root = home.join("data");
        fs::create_dir_all(&root).unwrap();
        let db = root.join("workspace.db");
        migrations::migrate(&db).unwrap();
        native_runtime::create_session(&db).unwrap();
        let state = RuntimeData::new(db).unwrap();
        Self {
            state,
            home,
            keep: false,
        }
    }
    fn call(&mut self, method: &str, path: &str, body: Value, token: &str) -> Result<Value> {
        let mut conn = Connection::open(&self.state.db)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let url = tauri::Url::parse(&format!("http://local{path}")).unwrap();
        let result =
            native_runtime::dispatch(&tx, &mut self.state, 1, &url, method, &body, None, token);
        if result.is_ok() {
            tx.commit()?;
        }
        result
    }
    fn setup(&mut self) -> (Value, Vec<u8>, Vec<u8>) {
        let public = self
            .call("GET", "/api/vault/recovery-public-key", Value::Null, "")
            .unwrap();
        let dek = crypto::random(32);
        let salt = crypto::random(16);
        let nonce = crypto::random(12);
        let mut profile = json!({"envelope_version":1,"kdf_name":"argon2id","kdf_salt":crypto::encoded(&salt),"kdf_memory_kib":65536,"kdf_iterations":3,"kdf_parallelism":1,"recovery_key_id":public["key_id"],"questions":[{"question":"测试问题","answer":"test-answer"}]});
        let key = crypto::derive("native-test-master", &profile).unwrap();
        profile["wrapped_dek"] = json!(crypto::encoded(
            &crypto::encrypt(&key, &nonce, &dek, b"dba-vault:profile:1:v1").unwrap()
        ));
        profile["wrapped_dek_nonce"] = json!(crypto::encoded(&nonce));
        let public =
            RsaPublicKey::from_public_key_pem(public["public_key_pem"].as_str().unwrap()).unwrap();
        let recovery = public
            .encrypt(
                &mut rand::rngs::OsRng,
                Oaep::new_with_label::<crypto_sha2::Sha256, _>("dba-vault-recovery-v1"),
                &dek,
            )
            .unwrap();
        profile["recovery_wrapped_dek"] = json!(crypto::encoded(&recovery));
        let created = self
            .call("POST", "/api/vault/profile", profile, "")
            .unwrap();
        (created, key.to_vec(), dek)
    }
    fn unlock(&mut self, key: &[u8]) -> String {
        self.call(
            "POST",
            "/api/vault/unlock",
            json!({"wrapping_key":crypto::encoded(key)}),
            "",
        )
        .unwrap()["token"]
            .as_str()
            .unwrap()
            .into()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = windows::delete_credential(&self.state.db, 1);
        if !self.keep {
            let _ = fs::remove_dir_all(&self.home);
        }
    }
}
fn item(dek: &[u8], name: &str, nonce: &[u8]) -> Value {
    let aad = format!("dba-vault:item:1:{name}:v1");
    let clear=br#"{"site":"test","url":"","username":"test","password":"test-only-secret","category":"test","notes":"","favorite":false}"#;
    json!({"item_key":name,"envelope_version":1,"nonce":crypto::encoded(nonce),"aad":aad,"ciphertext":crypto::encoded(&crypto::encrypt(dek,nonce,clear,aad.as_bytes()).unwrap())})
}
fn status(error: crate::desktop_db::CommandError) -> i64 {
    serde_json::to_value(error).unwrap()["status"]
        .as_i64()
        .unwrap()
}

#[test]
fn desktop_effects_release_the_writer_and_preserve_security_and_audit() {
    let f = Fixture::new();
    let token = native_runtime::create_session(&f.state.db).unwrap();
    let csrf = "desktop-effect-test-csrf";
    let conn = Connection::open(&f.state.db).unwrap();
    conn.execute(
        "UPDATE sessions SET csrf_hash=?1 WHERE token_hash=?2",
        rusqlite::params![crypto::digest(csrf), crypto::digest(&token)],
    )
    .unwrap();

    crate::desktop_db::external_change(&f.state.db, &token, csrf, "tauri", |user| {
        assert_eq!(user, 1);
        let mut peer = Connection::open(&f.state.db)?;
        peer.busy_timeout(std::time::Duration::from_millis(100))?;
        let tx = peer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO tasks(title) VALUES('child service write')", [])?;
        tx.commit()?;
        Ok(())
    })
    .unwrap();
    for (session, csrf, expected) in [
        ("invalid-session", csrf, 401),
        (token.as_str(), "invalid-csrf", 403),
    ] {
        let error = crate::desktop_db::external_change(
            &f.state.db,
            session,
            csrf,
            "tauri",
            |_| -> Result<()> { panic!("unauthorized desktop effect ran") },
        )
        .unwrap_err();
        assert_eq!(status(error), expected);
    }
    let error =
        crate::desktop_db::external_change(&f.state.db, &token, csrf, "tauri", |_| -> Result<()> {
            Err(crate::desktop_db::CommandError::new(503, "service failed"))
        })
        .unwrap_err();
    assert_eq!(status(error), 503);
    let outcomes = crate::desktop_db::query_rows(&conn, "SELECT result FROM audit_events WHERE action='native-request' AND source='tauri' ORDER BY id", []).unwrap();
    assert_eq!(
        outcomes,
        json!([{"result":"success"},{"result":"denied"},{"result":"denied"},{"result":"failed"}])
            .as_array()
            .unwrap()
            .clone()
    );
}

#[test]
fn offline_recovery_preserves_items_and_revokes_sessions() {
    let mut f = Fixture::new();
    let (_, key, dek) = f.setup();
    let token = f.unlock(&key);
    let entry = f
        .call(
            "POST",
            "/api/vault/items",
            item(&dek, "offline_item_0000001", &crypto::random(12)),
            &token,
        )
        .unwrap();
    let mut conn = Connection::open(&f.state.db).unwrap();
    assert!(crate::native_recovery::recover(&mut conn, &f.state.root, Some(1), "short").is_err());
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    crate::native_recovery::recover(&mut conn, &f.state.root, Some(1), "new-native-password")
        .unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let next = backups::profile(&conn, 1).unwrap();
    let wrapping = crypto::derive("new-native-password", &next).unwrap();
    assert_eq!(
        &*crypto::decrypt_profile(&next, &wrapping, 1).unwrap(),
        &dek
    );
    assert!(crypto::decrypt_profile(&next, &key, 1).is_err());
    assert_eq!(
        conn.query_row(
            "SELECT ciphertext FROM vault_items WHERE id=?1",
            [entry["id"].as_i64().unwrap()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        entry["ciphertext"]
    );
}

#[test]
fn native_vault_items_and_grants_enforce_revision_and_nonce_rules() {
    let mut f = Fixture::new();
    let (_, key, dek) = f.setup();
    let token = f.unlock(&key);
    assert_eq!(
        status(
            f.call("GET", "/api/vault/items", Value::Null, "wrong")
                .unwrap_err()
        ),
        403
    );
    let entry = item(&dek, "native_item_00000001", &crypto::random(12));
    let created = f
        .call("POST", "/api/vault/items", entry.clone(), &token)
        .unwrap();
    assert_eq!(
        status(
            f.call("POST", "/api/vault/items", entry.clone(), &token)
                .unwrap_err()
        ),
        409
    );
    let path = format!("/api/vault/items/{}", created["id"]);
    let mut updated = item(&dek, "native_item_00000001", &crypto::random(12));
    updated["revision"] = json!(1);
    assert_eq!(
        f.call("PUT", &path, updated.clone(), &token).unwrap()["revision"],
        2
    );
    assert_eq!(
        status(f.call("PUT", &path, updated, &token).unwrap_err()),
        409
    );
    assert_eq!(
        status(
            f.call("DELETE", &format!("{path}?revision=1"), Value::Null, &token)
                .unwrap_err()
        ),
        409
    );
    f.call("DELETE", &format!("{path}?revision=2"), Value::Null, &token)
        .unwrap();
    f.call("DELETE", "/api/vault/unlock", Value::Null, &token)
        .unwrap();
    assert_eq!(
        status(
            f.call("GET", "/api/vault/items", Value::Null, &token)
                .unwrap_err()
        ),
        403
    );
}
#[test]
fn native_backup_restore_and_recovery_keep_data_keys_compatible() {
    let mut f = Fixture::new();
    let (profile, key, dek) = f.setup();
    let token = f.unlock(&key);
    assert_eq!(
        &*crypto::recover(
            &f.state.root,
            profile["recovery_wrapped_dek"].as_str().unwrap()
        )
        .unwrap(),
        &dek
    );
    f.call(
        "POST",
        "/api/vault/items",
        item(&dek, "native_item_00000002", &crypto::random(12)),
        &token,
    )
    .unwrap();
    let backup = f
        .call("POST", "/api/vault/backups", Value::Null, "")
        .unwrap();
    let filename = backup["filename"].as_str().unwrap();
    let file = f
        .call(
            "GET",
            &format!("/api/vault/backups/{filename}"),
            Value::Null,
            &token,
        )
        .unwrap();
    assert_eq!(file["format"], backups::FORMAT);
    let snapshot = f
        .call("GET", "/api/vault/backup", Value::Null, &token)
        .unwrap();
    let restored=f.call("POST","/api/vault/backup/restore",json!({"confirm":"RESTORE","wrapping_key":crypto::encoded(&key),"expected_digest":snapshot["digest"],"items":snapshot["items"]}),&token).unwrap();
    assert_eq!(restored["item_count"], 1);
    assert!(restored["safety_backup"].is_string());
    assert_eq!(
        status(
            f.call("GET", "/api/vault/items", Value::Null, &token)
                .unwrap_err()
        ),
        403
    );
    let ticket = f
        .call(
            "POST",
            "/api/vault/recovery/verify",
            json!({"answers":["test-answer"]}),
            "",
        )
        .unwrap();
    f.call(
        "PUT",
        "/api/vault/recovery/reset",
        json!({"ticket":ticket["ticket"],"new_master_password":"new-native-master"}),
        "",
    )
    .unwrap();
    assert_eq!(
        status(
            f.call(
                "PUT",
                "/api/vault/recovery/reset",
                json!({"ticket":ticket["ticket"],"new_master_password":"other-password"}),
                ""
            )
            .unwrap_err()
        ),
        403
    );
    let current = f
        .call("GET", "/api/vault/profile", Value::Null, "")
        .unwrap()["profile"]
        .clone();
    let key = crypto::derive("new-native-master", &current).unwrap();
    assert_eq!(&*crypto::decrypt_profile(&current, &key, 1).unwrap(), &dek);
    let token = f.unlock(&key);
    assert_eq!(
        f.call("GET", "/api/vault/items", Value::Null, &token)
            .unwrap()["total"],
        1
    );
}
#[test]
fn backup_retention_separates_safety_copies_and_rejects_stale_restores() {
    let mut f = Fixture::new();
    let (_, key, dek) = f.setup();
    let token = f.unlock(&key);
    let snapshot = f
        .call("GET", "/api/vault/backup", Value::Null, &token)
        .unwrap();
    f.call(
        "POST",
        "/api/vault/items",
        item(&dek, "native_item_00000002", &crypto::random(12)),
        &token,
    )
    .unwrap();
    let error = f
        .call(
            "POST",
            "/api/vault/backup/restore",
            json!({
                "confirm": "RESTORE", "wrapping_key": crypto::encoded(&key),
                "expected_digest": snapshot["digest"], "items": snapshot["items"]
            }),
            &token,
        )
        .unwrap_err();
    assert_eq!(status(error), 409);
    assert_eq!(
        f.call("GET", "/api/vault/backup", Value::Null, &token)
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.call(
        "PUT",
        "/api/vault/backup-settings",
        json!({"interval_hours":0, "retention":3}),
        "",
    )
    .unwrap();
    let conn = Connection::open(&f.state.db).unwrap();
    let data = &f.state.root;
    assert!(backups::scheduled(&conn, data, 1, false).unwrap().is_none());
    for _ in 0..6 {
        backups::save(&conn, data, 1, "safety").unwrap();
        backups::save(&conn, data, 1, "manual").unwrap();
    }
    let entries = backups::entries(&conn, data, 1).unwrap();
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["kind"] == "safety")
            .count(),
        5
    );
    assert_eq!(entries.len(), 8);
}

#[test]
fn auto_unlock_respects_explicit_lock_and_credential_removal() {
    let mut f = Fixture::new();
    let (_, key, _) = f.setup();
    let token = f.unlock(&key);
    let path = "/api/vault/auto-unlock";
    assert!(f.call("PUT", path, json!({"enabled":true}), "").is_err());
    f.call("PUT", path, json!({"enabled":true}), &token)
        .unwrap();
    f.call(
        "DELETE",
        "/api/vault/unlock?block_auto_unlock=false",
        Value::Null,
        &token,
    )
    .unwrap();
    let grant = f.call("POST", path, Value::Null, "").unwrap();
    let renewed = grant["token"].as_str().unwrap();
    assert!(renewed != token);
    f.call("DELETE", "/api/vault/unlock", Value::Null, renewed)
        .unwrap();
    assert!(f.call("POST", path, Value::Null, "").unwrap().is_null());
    let token = f.unlock(&key);
    f.call("PUT", path, json!({"enabled":false}), &token)
        .unwrap();
    assert_eq!(
        f.call("GET", path, Value::Null, "").unwrap()["enabled"],
        false
    );
    assert!(f.call("POST", path, Value::Null, "").unwrap().is_null());
}

#[test]
fn native_failed_verification_survives_runtime_restart() {
    let mut f = Fixture::new();
    let _ = f.setup();
    for _ in 0..5 {
        assert!(f
            .call(
                "POST",
                "/api/vault/unlock",
                json!({"wrapping_key":crypto::encoded(&[0u8;32])}),
                ""
            )
            .is_err());
    }
    // Keep the persistence assertion independent of the one-second first
    // cooldown while installer compression can saturate the same test disk.
    for _ in 0..5 {
        f.state.failed("vault-unlock:1").unwrap();
    }
    assert_eq!(
        status(
            f.call(
                "POST",
                "/api/vault/unlock",
                json!({"wrapping_key":crypto::encoded(&[0u8;32])}),
                ""
            )
            .unwrap_err()
        ),
        429
    );
    let runtime = RuntimeData::new(f.state.db.clone()).unwrap();
    assert!(runtime.limit("vault-unlock:1").is_err());
}
#[test]
fn native_profile_and_scan_preserve_text_and_capability_boundaries() {
    let mut f = Fixture::new();
    let source = f.home.join("allowed/Windows/安全与权限");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("first.md"), "# 测试文档\n").unwrap();
    fs::write(source.join("other.sql"), "SELECT 1;").unwrap();
    fs::write(f.home.join("local-capabilities.json"),serde_json::to_vec(&json!({"allowed_roots":[f.home.join("allowed")],"allowed_actions":["open","scan","folder","edit","pick-folder"]})).unwrap()).unwrap();
    assert_eq!(
        status(
            f.call("POST", "/api/scan/run", json!({"paths":[f.home]}), "")
                .unwrap_err()
        ),
        403
    );
    let scan = f
        .call("POST", "/api/scan/run", json!({"paths":[source]}), "")
        .unwrap();
    assert_eq!(scan["proposed"], 2);
    let result = f
        .call(
            "POST",
            "/api/scan/commit",
            json!({"items":scan["items"]}),
            "",
        )
        .unwrap();
    assert_eq!(result["imported"]["article"], 1);
    assert_eq!(result["imported"]["script"], 1);
    let repeated = f
        .call(
            "POST",
            "/api/scan/commit",
            json!({"items":scan["items"]}),
            "",
        )
        .unwrap();
    assert_eq!(repeated["imported"]["skipped"], 2);
    let conn = Connection::open(&f.state.db).unwrap();
    let id: i64 = conn
        .query_row("SELECT id FROM articles", [], |r| r.get(0))
        .unwrap();
    let preview = f
        .call(
            "GET",
            &format!("/api/articles/{id}/visual-preview"),
            Value::Null,
            "",
        )
        .unwrap();
    let url = preview["viewer_url"].as_str().unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let response = client.get(url).header("Range", "bytes=0-3").send().unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.bytes().unwrap().len(), 4);
    fs::write(source.join("inside.png"), b"local-image").unwrap();
    let assets = preview["asset_url"].as_str().unwrap();
    let image = client
        .get(format!("{assets}?path=inside.png"))
        .send()
        .unwrap();
    assert_eq!(image.status(), 200);
    assert_eq!(image.bytes().unwrap().as_ref(), b"local-image");
    assert!(!client
        .get(format!("{assets}?path=other.sql"))
        .send()
        .unwrap()
        .status()
        .is_success());
    fs::write(f.home.join("allowed/outside.png"), b"test-only-image").unwrap();
    let asset = format!(
        "{}?path=../../outside.png",
        preview["asset_url"].as_str().unwrap()
    );
    assert_eq!(client.get(asset).send().unwrap().status(), 403);
    let settings = f
        .call("GET", "/api/desktop/settings", Value::Null, "")
        .unwrap();
    assert_eq!(settings["browser_enabled"], false);
    assert_eq!(
        f.call("GET", "/api/auth/profile", Value::Null, "").unwrap()["revision"],
        1
    );
    let tx = conn.unchecked_transaction().unwrap();
    let url = tauri::Url::parse("http://local/api/auth/profile").unwrap();
    native_runtime::dispatch(&tx,&mut f.state,1,&url,"PUT",&json!({"display_name":"本机测试","avatar":null,"work_role":"DBA","specialties":["SQL","sql"],"bio":"test"}),Some(1),"").unwrap();
    tx.commit().unwrap();
    let profile = f.call("GET", "/api/auth/profile", Value::Null, "").unwrap();
    assert_eq!(profile["display_name"], "本机测试");
    assert_eq!(profile["specialties"], json!(["SQL"]));
}
#[test]
fn legacy_python_format_vectors() {
    // Non-secret synthetic bytes 0..32, encoded by argon2-cffi and cryptography.
    let profile = json!({"wrapped_dek_nonce": "AAECAwQFBgcICQoL", "wrapped_dek": "jimZe4imRGzWa5NU_-5QtTsGtdIdzAvoEHbhI5kSaD4simyBex5mRuCF-8YwZpXC", "kdf_salt": "AAECAwQFBgcICQoLDA0ODw", "kdf_memory_kib": 65536, "kdf_iterations": 3, "kdf_parallelism": 1});
    let key = crypto::derive("legacy-fixture", &profile).unwrap();
    let bytes: Vec<u8> = (0..32).collect();
    assert_eq!(
        &*crypto::decrypt_profile(&profile, &key, 1).unwrap(),
        &bytes
    );
    assert!(crypto::decrypt_profile(&profile, &key, 2).is_err());
    assert!(crypto::verify_answer("test-answer","$argon2id$v=19$m=65536,t=3,p=4$AAECAwQFBgcICQoLDA0ODw$LLh7/IANp7zRCsFCN87RZiGIzEm4yQj47WtxI6ka3Uk"));
    let fernet = fernet::Fernet::new(&(crypto::encoded(&bytes) + "=")).unwrap();
    assert_eq!(fernet.decrypt("gAAAAABrImiote4NX5h5qGox4CrQhjD1mX7stv71uhPRKsB2CZIXD-jeb0FETrMtfmAdy4Gu57huuOJSnT65PykiKyUVHVqqvWMPdjS1O85DvXeGco321cc=").unwrap(), b"legacy-compatibility");
    let document = json!({"z":[{"b":1,"a":2}],"a":"中文"});
    assert_eq!(
        String::from_utf8(backups::canonical(&document)).unwrap(),
        r#"{"a":"中文","z":[{"a":2,"b":1}]}"#
    );
}

#[test]
fn device_key_and_file_identity_are_bound_to_their_source() {
    let f = Fixture::new();
    let db = &f.state.db;
    let key = crypto::random(32);
    windows::save_credential(db, 1, "test-profile", &key).unwrap();
    assert_eq!(
        &*windows::credential(db, 1, "test-profile").unwrap().unwrap(),
        &key
    );
    assert!(windows::credential(db, 1, "other-profile")
        .unwrap()
        .is_none());
    let copy = f.home.join("other");
    fs::write(&copy, b"fixture").unwrap();
    assert_ne!(
        windows::file_id(db).unwrap(),
        windows::file_id(&copy).unwrap()
    );
    windows::delete_credential(db, 1).unwrap();
    assert!(windows::credential(db, 1, "test-profile")
        .unwrap()
        .is_none());
}

#[test]
fn native_real_viewer_converts_and_invalidates_office_cache() {
    if std::env::var_os("DBA_FILE_VIEWER_HOME").is_none() {
        return;
    }
    let mut f = Fixture::new();
    f.keep = true;
    let source = f.home.join("allowed");
    fs::create_dir_all(&source).unwrap();
    let sample = source.join("native-office.xls");
    fs::write(&sample,r#"<?xml version="1.0"?><Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet" xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet"><Worksheet ss:Name="Native"><Table><Row><Cell><Data ss:Type="String">Native viewer acceptance</Data></Cell></Row></Table></Worksheet></Workbook>"#).unwrap();
    fs::write(
        f.state.files.capability_path(),
        serde_json::to_vec(&json!({"allowed_roots":[source],"allowed_actions":["open"]})).unwrap(),
    )
    .unwrap();
    let conn = Connection::open(&f.state.db).unwrap();
    conn.execute(
        "INSERT INTO articles(title,file_path) VALUES('Native Office preview',?1)",
        [sample.to_string_lossy()],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    let preview = f
        .call(
            "GET",
            &format!("/api/articles/{id}/visual-preview"),
            Value::Null,
            "",
        )
        .unwrap();
    let url = preview["viewer_url"].as_str().unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .unwrap();
    let response = client.get(url).send().unwrap();
    assert!(response.status().is_success());
    let html = response.text().unwrap();
    assert!(
        html.contains("iframe"),
        "Office preview did not produce a document view"
    );
    assert!(html.contains("Native viewer acceptance"));
    assert!(html.contains("sandbox=\"allow-scripts\""));
    let cache = f.state.root.join("file-viewer/cache");
    let cached = fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(cached.extension().unwrap(), "html");
    let modified = fs::metadata(&cached).unwrap().modified().unwrap();
    assert!(client.get(url).send().unwrap().status().is_success());
    assert_eq!(fs::metadata(&cached).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);

    let original = fs::read_to_string(&sample).unwrap();
    let changed = original.replace("Native viewer acceptance", "Updated workbook");
    fs::write(&sample, &changed).unwrap();
    let html = client.get(url).send().unwrap().text().unwrap();
    assert!(html.contains("Updated workbook"));
    assert!(!html.contains("Native viewer acceptance"));
    assert_eq!(fs::read_to_string(&sample).unwrap(), changed);
    fs::remove_file(&sample).unwrap();
    assert_eq!(client.get(url).send().unwrap().status(), 403);
    f.keep = false;
}
#[test]
fn native_preview_routes_limit_access_to_the_granted_file() {
    let mut f = Fixture::new();
    let source = f.home.join("allowed");
    fs::create_dir(&source).unwrap();
    let sample = source.join("原文件 #1.pdf");
    fs::write(&sample, b"%PDF-sample").unwrap();
    fs::write(source.join("other.pdf"), b"unrelated").unwrap();
    fs::write(
        f.state.files.capability_path(),
        serde_json::to_vec(&json!({"allowed_roots":[source],"allowed_actions":["open"]})).unwrap(),
    )
    .unwrap();
    let conn = Connection::open(&f.state.db).unwrap();
    conn.execute(
        "INSERT INTO articles(title,file_path) VALUES('PDF',?1)",
        [sample.to_string_lossy()],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    let api = format!("/api/articles/{id}/visual-preview");
    let preview = f.call("GET", &api, Value::Null, "").unwrap();
    assert_eq!(preview["viewer"], "local");
    let url = tauri::Url::parse(preview["viewer_url"].as_str().unwrap()).unwrap();
    let token = url.path_segments().unwrap().nth(1).unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let denied = url.join("/viewer/invalid/open").unwrap();
    assert_eq!(client.get(denied).send().unwrap().status(), 403);
    let invalid = url.join("pdfjs/%2e%2e%5cother.pdf").unwrap();
    assert_eq!(client.get(invalid).send().unwrap().status(), 404);
    let file = url
        .join(&format!("/preview-file/{token}/other.pdf"))
        .unwrap();
    let response = client
        .get(file)
        .header("Range", "bytes=0-3")
        .send()
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.bytes().unwrap().as_ref(), b"%PDF");
    let unsafe_file = source.join("setup.exe");
    fs::write(&unsafe_file, b"test").unwrap();
    conn.execute(
        "UPDATE articles SET file_path=?1 WHERE id=?2",
        rusqlite::params![unsafe_file.to_string_lossy(), id],
    )
    .unwrap();
    assert_eq!(
        f.call("GET", &api, Value::Null, "").unwrap_err().status,
        415
    );
}
#[test]
fn native_scan_indexes_sources_and_previews_without_persisting_contents() {
    let mut f = Fixture::new();
    let source = f.home.join("allowed");
    fs::create_dir_all(&source).unwrap();
    let text = "-- 中文脚本\nSELECT 1;";
    let (gbk, _, _) = encoding_rs::GBK.encode(text);
    let mut utf16 = vec![0xff, 0xfe];
    for unit in text.encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let files = vec![
        ("gbk.sql", gbk.into_owned()),
        ("utf16.ps1", utf16),
        ("large.sh", vec![b'x'; 512 * 1024 + 1]),
        ("notes.md", b"# document".to_vec()),
        ("package.zip", vec![0xff; 512 * 1024 + 1]),
    ];
    for (name, bytes) in &files {
        fs::write(source.join(name), bytes).unwrap();
    }
    fs::write(
        f.home.join("local-capabilities.json"),
        serde_json::to_vec(&json!({
            "allowed_roots": [source], "allowed_actions": ["open", "scan"]
        }))
        .unwrap(),
    )
    .unwrap();
    let scan = f
        .call("POST", "/api/scan/run", json!({"paths": [source]}), "")
        .unwrap();
    assert_eq!(scan["proposed"], 5);
    let imported = f
        .call(
            "POST",
            "/api/scan/commit",
            json!({"items": scan["items"]}),
            "",
        )
        .unwrap();
    assert_eq!(
        imported["imported"],
        json!({"script":3,"article":1,"resource":1,"skipped":0})
    );
    let conn = Connection::open(&f.state.db).unwrap();
    let contents: i64 = conn.query_row("SELECT (SELECT COUNT(*) FROM scripts WHERE content != '') + (SELECT COUNT(*) FROM articles WHERE content != '')", [], |r| r.get(0)).unwrap();
    assert_eq!(contents, 0);
    let resource_path: String = conn
        .query_row("SELECT path FROM resources", [], |r| r.get(0))
        .unwrap();
    assert_eq!(PathBuf::from(resource_path), source.join("package.zip"));
    for name in ["gbk", "utf16", "large"] {
        let id: i64 = conn
            .query_row("SELECT id FROM scripts WHERE title=?1", [name], |r| {
                r.get(0)
            })
            .unwrap();
        let preview = f
            .call(
                "GET",
                &format!("/api/scripts/{id}/file-preview"),
                Value::Null,
                "",
            )
            .unwrap();
        if name == "large" {
            assert_eq!(preview["truncated"], true);
            assert_eq!(preview["content"].as_str().unwrap().len(), 512 * 1024);
        } else {
            assert_eq!(preview["content"], text);
            assert_eq!(preview["truncated"], false);
        }
        let content: String = conn
            .query_row("SELECT content FROM scripts WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(content.is_empty());
    }
    // Reimport must preserve user edits to an existing indexed record.
    conn.execute(
        "UPDATE scripts SET content='manual edit' WHERE title='gbk'",
        [],
    )
    .unwrap();
    let repeated = f
        .call(
            "POST",
            "/api/scan/commit",
            json!({"items": scan["items"]}),
            "",
        )
        .unwrap();
    assert_eq!(repeated["imported"]["skipped"], 5);
    let content: String = conn
        .query_row("SELECT content FROM scripts WHERE title='gbk'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(content, "manual edit");
    for (name, bytes) in &files {
        assert_eq!(fs::read(source.join(name)).unwrap(), *bytes);
    }
}
