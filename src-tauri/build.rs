const COMMANDS: &[&str] = &[
    "dashboard_stats",
    "dashboard_recent_tasks",
    "dashboard_database_distribution",
    "tasks_list",
    "tasks_detail",
    "tasks_create",
    "tasks_update",
    "tasks_delete",
    "resources_list",
    "resources_facets",
    "resources_detail",
    "resources_create",
    "resources_update",
    "resources_delete",
    "customers_list",
    "customers_detail",
    "customers_create",
    "customers_update",
    "customers_delete",
    "library_list",
    "library_facets",
    "library_detail",
    "library_create",
    "library_update",
    "library_delete",
    "script_recent_views",
    "script_record_view",
    "script_version",
    "global_search",
    "desktop_painted",
    "account_status",
    "vault_profile",
    "native_request",
];

fn main() {
    println!("cargo:rerun-if-env-changed=VITE_APP_VERSION");
    println!(
        "cargo:rustc-env=DBA_APP_VERSION={}",
        std::env::var("VITE_APP_VERSION").unwrap_or_else(|_| "0.1.0".into())
    );
    let root = std::path::Path::new("../server/backend/migrations");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files: Vec<_> = std::fs::read_dir(root)
        .expect("read migrations")
        .map(|entry| entry.expect("migration entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    files.sort();
    let mut generated = String::from("pub const MIGRATIONS: &[(i64, &str, &str)] = &[\n");
    for (index, path) in files.iter().enumerate() {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let (version, name) = stem.split_once('_').expect("migration filename");
        let version: usize = version.parse().expect("migration number");
        assert_eq!(version, index + 1, "migration versions must be contiguous");
        let sql = std::fs::read_to_string(path).expect("migration SQL");
        generated.push_str(&format!("({version}, {name:?}, {sql:?}),\n"));
    }
    assert!(!files.is_empty(), "database migrations are required");
    generated.push_str("];\n");
    std::fs::write(
        std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("migrations.rs"),
        generated,
    )
    .expect("embed migrations");
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to configure the DBA Workbench desktop application");
}
