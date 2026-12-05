//! The desktop and HTTP service share the same versioned SQL and backup convention.
use rusqlite::{backup::Backup, Connection, TransactionBehavior};
use std::{collections::BTreeSet, fs, io, path::Path, time::Duration};

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn invalid(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::new(io::ErrorKind::InvalidData, message.into()).into()
}

fn tables(conn: &Connection) -> Result<BTreeSet<String>> {
    Ok(conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn versions(conn: &Connection) -> Result<BTreeSet<i64>> {
    if !tables(conn)?.contains("schema_migrations") {
        return Ok(BTreeSet::new());
    }
    Ok(conn
        .prepare("SELECT version FROM schema_migrations ORDER BY version")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn baseline(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !versions(&tx)?.is_empty() {
        return Ok(());
    }
    let existing = tables(&tx)?;
    if existing.iter().all(|name| name == "schema_migrations") {
        return Ok(());
    }
    for required in [
        "articles",
        "audit_events",
        "communications",
        "contacts",
        "customers",
        "passwords",
        "resources",
        "scan_dirs",
        "script_versions",
        "scripts",
        "tasks",
    ] {
        if !existing.contains(required) {
            return Err(invalid(format!(
                "database cannot be baselined; missing legacy table: {required}"
            )));
        }
    }
    for (table, required) in [
        ("articles", &["file_path", "wb_db", "revision"][..]),
        ("customers", &["wb_person", "wb_contact", "revision"][..]),
        ("resources", &["wb_db", "revision"][..]),
        ("scripts", &["file_path", "wb_type", "revision"][..]),
        ("tasks", &["revision"][..]),
    ] {
        let columns: BTreeSet<String> = tx
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))?
            .query_map([], |row| row.get(1))?
            .collect::<rusqlite::Result<_>>()?;
        if required.iter().any(|name| !columns.contains(*name)) {
            return Err(invalid(format!(
                "database cannot be baselined; missing columns in {table}"
            )));
        }
    }
    tx.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL,
        applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO schema_migrations(version, name) VALUES(1, 'initial'); PRAGMA user_version = 1;")?;
    tx.commit()?;
    Ok(())
}

fn backup_before_upgrade(conn: &Connection, path: &Path, suffix: &str) -> Result<()> {
    let name = path
        .file_stem()
        .ok_or_else(|| invalid("invalid database path"))?
        .to_string_lossy();
    let destination = path.with_file_name(format!("{name}.{suffix}.db"));
    if destination.exists() {
        return Ok(());
    }
    // Build a complete SQLite snapshot (including WAL pages), then publish it
    // without replacing any recovery material another process may have created.
    let temporary = path.with_file_name(format!(
        "{name}.{suffix}.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut target = Connection::open(&temporary)?;
        Backup::new(conn, &mut target)?.run_to_completion(128, Duration::from_millis(10), None)?;
        drop(target);
        match fs::hard_link(&temporary, &destination) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.into()),
        }
    })();
    if result.is_ok() {
        fs::remove_file(temporary)?;
    }
    result
}

pub fn migrate(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let current: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let latest = MIGRATIONS.last().unwrap().0;
    if current > latest {
        return Err(invalid(format!(
            "database schema version {current} is newer than supported version {latest}"
        )));
    }
    conn.pragma_update(None, "foreign_keys", true)?;
    baseline(&mut conn)?;
    let applied = versions(&conn)?;
    if applied.iter().copied().collect::<Vec<_>>() != (1..=applied.len() as i64).collect::<Vec<_>>()
        || applied.iter().any(|v| *v > latest)
    {
        return Err(invalid("migration history mismatch"));
    }
    for &(version, name, sql) in MIGRATIONS {
        if applied.contains(&version) {
            continue;
        }
        if matches!(version, 17 | 18 | 19 | 20 | 21 | 22)
            && conn.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |row| {
                row.get::<_, bool>(0)
            })?
        {
            let suffix = match version {
                17 => "before-local-profiles",
                18 => "before-task-notifications",
                19 => "before-notification-recheck",
                20 => "before-notification-draft-tests",
                21 => "before-notification-phone-display",
                _ => "before-notification-settings-recheck",
            };
            backup_before_upgrade(&conn, path, suffix)?;
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Recheck inside the write lock: a second host may have upgraded the DB.
        if !versions(&tx)?.contains(&version) {
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations(version, name) VALUES(?1, ?2)",
                rusqlite::params![version, name],
            )?;
            tx.pragma_update(None, "user_version", version)?;
        }
        tx.commit()?;
    }
    if versions(&conn)? != (1..=latest).collect() {
        return Err(invalid("migration history mismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Database(std::path::PathBuf);
    impl Database {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("native-migrations-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            Self(root.join("workspace.db"))
        }
    }
    impl Drop for Database {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }
    fn old_database(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        for &(version, name, sql) in &MIGRATIONS[..16] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations(version,name) VALUES(?1,?2)",
                rusqlite::params![version, name],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
        }
        conn
    }
    #[test]
    fn fresh_database_and_repeated_upgrade() {
        let db = Database::new();
        migrate(&db.0).unwrap();
        migrate(&db.0).unwrap();
        let conn = Connection::open(&db.0).unwrap();
        assert_eq!(versions(&conn).unwrap().len(), MIGRATIONS.len());
        assert_eq!(
            conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
    #[test]
    fn legacy_baseline_preserves_records() {
        let db = Database::new();
        let conn = Connection::open(&db.0).unwrap();
        conn.execute_batch(MIGRATIONS[0].2).unwrap();
        conn.execute(
            "INSERT INTO articles(title,content) VALUES('kept','body')",
            [],
        )
        .unwrap();
        drop(conn);
        migrate(&db.0).unwrap();
        assert_eq!(
            Connection::open(&db.0)
                .unwrap()
                .query_row("SELECT content FROM articles", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "body"
        );
    }
    #[test]
    fn upgrade_preserves_ciphertext_and_creates_pre_migration_backup() {
        let db = Database::new();
        let conn = old_database(&db.0);
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute(
            "INSERT INTO users(id,username,password_hash) VALUES(7,'owner','old-hash')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO vault_items(user_id,envelope_version,ciphertext,nonce,aad) VALUES(7,1,'encrypted','nonce','aad')",[]).unwrap();
        migrate(&db.0).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT ciphertext FROM vault_items WHERE user_id=7",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "encrypted"
        );
        assert_eq!(
            conn.query_row("SELECT password_hash FROM users WHERE id=7", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
            "!"
        );
        let backup =
            Connection::open(db.0.with_file_name("workspace.before-local-profiles.db")).unwrap();
        assert_eq!(
            backup
                .query_row("SELECT password_hash FROM users WHERE id=7", [], |r| r
                    .get::<_, String>(
                    0
                ))
                .unwrap(),
            "old-hash"
        );
        assert_eq!(versions(&backup).unwrap().len(), 16);
    }
    #[test]
    fn rejects_future_database_without_upgrading() {
        let db = Database::new();
        let conn = old_database(&db.0);
        conn.pragma_update(None, "user_version", 999).unwrap();
        assert!(migrate(&db.0).is_err());
        assert_eq!(versions(&conn).unwrap().len(), 16);
    }
    #[test]
    fn rejects_broken_history_before_applying_changes() {
        let db = Database::new();
        let conn = old_database(&db.0);
        conn.execute("DELETE FROM schema_migrations WHERE version=5", [])
            .unwrap();
        assert!(migrate(&db.0).is_err());
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            16
        );
    }
    #[test]
    fn rejects_unknown_legacy_schema() {
        let db = Database::new();
        let conn = Connection::open(&db.0).unwrap();
        conn.execute_batch("CREATE TABLE unrelated(id INTEGER)")
            .unwrap();
        assert!(migrate(&db.0).is_err());
        assert!(!tables(&conn).unwrap().contains("schema_migrations"));
    }
    #[test]
    fn failed_migration_rolls_back_partial_schema_changes() {
        let db = Database::new();
        let conn = Connection::open(&db.0).unwrap();
        conn.execute_batch(MIGRATIONS[0].2).unwrap();
        conn.execute_batch(
            "INSERT INTO schema_migrations(version,name) VALUES(1,'initial');
            PRAGMA user_version=1; CREATE TABLE vault_profiles(id INTEGER);",
        )
        .unwrap();
        assert!(migrate(&db.0).is_err());
        let present = tables(&conn).unwrap();
        assert!(!present.contains("roles"));
        assert!(!present.contains("users"));
        assert_eq!(versions(&conn).unwrap(), [1].into_iter().collect());
    }
    #[test]
    fn preserves_existing_recovery_backup() {
        let db = Database::new();
        let conn = old_database(&db.0);
        conn.execute(
            "INSERT INTO users(username,password_hash) VALUES('owner','old-hash')",
            [],
        )
        .unwrap();
        let backup = db.0.with_file_name("workspace.before-local-profiles.db");
        fs::write(&backup, b"previous recovery material").unwrap();
        migrate(&db.0).unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"previous recovery material");
    }
    #[test]
    fn baseline_waits_for_peer_and_keeps_newer_history() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static WAITING: AtomicBool = AtomicBool::new(false);
        WAITING.store(false, Ordering::SeqCst);
        let db = Database::new();
        let mut blocker = Connection::open(&db.0).unwrap();
        blocker.execute_batch(MIGRATIONS[0].2).unwrap();
        let tx = blocker.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        tx.execute("INSERT INTO schema_migrations(version,name) VALUES(1,'initial')", []).unwrap();
        tx.execute_batch(MIGRATIONS[1].2).unwrap();
        tx.execute("INSERT INTO schema_migrations(version,name) VALUES(2,'peer')", []).unwrap();
        tx.pragma_update(None, "user_version", 2).unwrap();
        let path = db.0.clone();
        let worker = std::thread::spawn(move || {
            let mut conn = Connection::open(path).unwrap();
            conn.busy_handler(Some(|_| {
                WAITING.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            })).unwrap();
            baseline(&mut conn).map_err(|error| error.to_string())
        });
        for _ in 0..2000 {
            if WAITING.load(Ordering::SeqCst) { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(WAITING.load(Ordering::SeqCst), "baseline did not wait for the peer transaction");
        tx.commit().unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(versions(&blocker).unwrap(), [1, 2].into_iter().collect());
        assert_eq!(blocker.pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0)).unwrap(), 2);
    }
    #[test]
    fn concurrent_hosts_apply_each_migration_once() {
        let db = Database::new();
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let path = db.0.clone();
                std::thread::spawn(move || migrate(&path).map_err(|error| error.to_string()))
            })
            .collect();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
        assert_eq!(
            versions(&Connection::open(&db.0).unwrap()).unwrap().len(),
            MIGRATIONS.len()
        );
    }
}
