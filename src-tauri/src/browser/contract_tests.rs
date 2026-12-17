use super::*;
use crate::{
    migrations,
    native_runtime::{NativeRuntime, RuntimeData},
};
use std::{fs, path::PathBuf, process::Command};

struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = crate::native_windows::delete_credential(&self.0.join("data/workspace.db"), 1);
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Build the real application state without the tray, scheduler or a user data directory.
fn isolated(test: impl FnOnce(&AppHandle, &std::path::Path)) {
    let home = Home(std::env::temp_dir().join(format!("workbench-test-{}", uuid::Uuid::new_v4())));
    let root = home.0.join("data");
    fs::create_dir_all(&root).unwrap();
    let db = root.join("workspace.db");
    migrations::migrate(&db).unwrap();
    let ws = Workspace::open(db.clone(), "http://dba.localhost/".parse().unwrap()).unwrap();
    let state = RuntimeData::new(db.clone()).unwrap();
    let app = tauri::Builder::default()
        .any_thread()
        .manage(ws)
        .manage(NativeRuntime(Arc::new(tauri::async_runtime::Mutex::new(
            state,
        ))))
        .build(tauri::generate_context!())
        .unwrap();
    test(app.handle(), &db);
}

#[test]
#[ignore = "run separately with a built frontend and Edge"]
fn playwright() {
    isolated(|app, db| {
        let home = db.parent().unwrap().parent().unwrap();
        let documents = home.join("documents");
        fs::create_dir(&documents).unwrap();
        fs::write(
            home.join("local-capabilities.json"),
            serde_json::to_vec(&json!({
                "allowed_roots":[documents],"allowed_actions":["scan","open"]
            }))
            .unwrap(),
        )
        .unwrap();
        let server = Service::start(app.clone()).unwrap();
        app.state::<NativeRuntime>()
            .0
            .blocking_lock()
            .files
            .set_browser_origin(Some(server.origin.clone()));
        let frontend = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("frontend");
        let run = Command::new("node")
            .current_dir(&frontend)
            .args([
                "node_modules/@playwright/test/cli.js",
                "test",
                "--workers=1",
                "--reporter=list",
                "--output",
            ])
            .arg(db.parent().unwrap().join("results"))
            .env("WORKBENCH_E2E_DOCUMENTS", documents)
            .env("WORKBENCH_E2E_URL", server.launch_url())
            .env_remove("DEBUG")
            .status()
            .unwrap();
        assert!(run.success(), "Playwright failed");
    });
}

struct Api<'a> {
    app: &'a AppHandle,
    csrf: String,
}
impl Api<'_> {
    fn request(&self, method: &str, path: &str, body: Value, rev: Option<i64>) -> Result<Value> {
        let url = Url::parse(&format!("http://localhost/api/{path}")).unwrap();
        tauri::async_runtime::block_on(route(
            self.app,
            url,
            method.into(),
            body,
            rev,
            self.csrf.clone(),
            String::new(),
        ))
    }
    fn get(&self, path: &str) -> Value {
        self.request("GET", path, Value::Null, None).unwrap()
    }
    fn post(&self, path: &str, data: Value) -> Value {
        self.request("POST", path, data, None).unwrap()
    }
}
#[test]
fn rust_http_contracts() {
    isolated(|app, db| {
        let mut api = Api {
            app,
            csrf: String::new(),
        };
        api.csrf = api.get("auth/status")["csrf_token"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(api.get("tasks/")["total"], 0);
        assert_eq!(api.get("dashboard/recent-tasks"), json!([]));
        assert!(api.get("dashboard/stats").is_object());
        assert_eq!(
            api.request("GET", "export/all", Value::Null, None)
                .unwrap_err()
                .status,
            404
        );
        let conn = rusqlite::Connection::open(db).unwrap();
        let invalid = Api {
            app,
            csrf: "wrong".into(),
        };
        assert_eq!(
            invalid
                .request("POST", "tasks/", json!({"title":"blocked"}), None)
                .unwrap_err()
                .status,
            403
        );
        assert_eq!(api.get("tasks/")["total"], 0);
        tasks_and_archive(&api, &conn);
        customer_pages(&api);
        libraries_and_facets(&api);
        search_and_concurrency(&api);
        for result in ["success", "failed", "denied"] {
            assert!(conn.query_row("SELECT EXISTS(SELECT 1 FROM audit_events WHERE source='browser' AND result=?1)",[result],|r|r.get::<_,bool>(0)).unwrap());
        }
    });
}
fn fields(rows: &Value, key: &str) -> Vec<Value> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| r[key].clone())
        .collect()
}

fn tasks_and_archive(api: &Api, conn: &rusqlite::Connection) {
    assert_eq!(
        api.request("POST", "tasks/", json!({}), None)
            .unwrap_err()
            .status,
        422
    );
    assert_eq!(
        api.request(
            "POST",
            "tasks/",
            json!({"title":"invalid","customer_id":900}),
            None
        )
        .unwrap_err()
        .status,
        400
    );
    for (title, priority, status, due) in [
        ("低逾期", "低", "进行中", "2000-01-01"),
        ("高逾期", "高", "待处理", "2000-01-01"),
        ("待处理", "中", "待处理", ""),
        ("高未来", "高", "进行中", "2099-01-01"),
        ("无日期", "高", "进行中", ""),
        ("高进行中", "高", "进行中", "2001-01-01"),
    ] {
        let row = api.post(
            "tasks/",
            json!({"title":title,"priority":priority,"status":status,"due_date":due}),
        );
        if due.is_empty() {
            assert_eq!(row["is_overdue"], 0);
        }
    }
    let recent = api.get("dashboard/recent-tasks");
    assert_eq!(
        fields(&recent, "title"),
        ["高进行中", "高逾期", "低逾期", "高未来", "无日期", "待处理"]
    );
    let mut ids = Vec::new();
    for page in 1..=3 {
        let rows = api.get(&format!("tasks/?page={page}&page_size=2"));
        assert_eq!(rows["pages"], 3);
        ids.extend(fields(&rows["items"], "id"));
    }
    assert_eq!(ids, fields(&recent, "id"));
    assert_eq!(api.get("tasks/?overdue=1")["total"], 3);
    assert_eq!(api.get("dashboard/stats")["task_overdue"], 3);
    let task = api.post(
        "tasks/",
        json!({"title":"归档任务","description":"保留说明","status":"已完成"}),
    );
    let id = task["id"].as_i64().unwrap();
    let path = format!("tasks/{id}");
    assert!(task["completed_at"].is_string());
    conn.execute(
        "UPDATE tasks SET completed_at=datetime('now','-15 days') WHERE id=?1",
        [id],
    )
    .unwrap();
    assert_eq!(
        api.get("tasks/?archived=1")["items"][0]["description"],
        "保留说明"
    );
    assert_eq!(api.get("tasks/")["total"], 6);
    assert_eq!(api.get(&path)["revision"], task["revision"]);
    let rev = task["revision"].as_i64();
    let restored = api
        .request("PUT", &path, json!({"status":"待处理"}), rev)
        .unwrap();
    assert!(restored["completed_at"].is_null());
    assert_eq!(api.get("tasks/?archived=1")["total"], 0);
    assert_eq!(
        api.request("DELETE", &path, Value::Null, rev)
            .unwrap_err()
            .status,
        409
    );
    api.request("DELETE", &path, Value::Null, restored["revision"].as_i64())
        .unwrap();
    assert_eq!(
        api.request("GET", &path, Value::Null, None)
            .unwrap_err()
            .status,
        404
    );
}

fn search_and_concurrency(api: &Api) {
    for (module, title, secondary) in [
        ("tasks", "title", "description"),
        ("customers", "name", "group_name"),
        ("resources", "name", "notes"),
        ("scripts", "title", "description"),
        ("articles", "title", "summary"),
    ] {
        let record = api.post(module, json!({(title):"TitleMatch",(secondary):"BodyOnly"}));
        let path = format!("{module}/{}", record["id"]);
        for keyword in ["BodyOnly", "%25", "_"] {
            assert_eq!(api.get(&format!("{module}/?keyword={keyword}"))["total"], 0);
        }
        assert_eq!(
            api.get(&format!("{module}/?keyword=TitleMatch"))["total"],
            1
        );
        let data = json!({(title):"TitleMatch updated"});
        let rev = record["revision"].as_i64();
        assert_eq!(
            api.request("PUT", &path, data.clone(), None)
                .unwrap_err()
                .status,
            428
        );
        let updated = api.request("PUT", &path, data.clone(), rev).unwrap();
        assert_eq!(
            api.request("PUT", &path, data, rev).unwrap_err().status,
            409
        );
        assert_eq!(
            api.request("DELETE", &path, Value::Null, rev)
                .unwrap_err()
                .status,
            409
        );
        assert_eq!(api.get(&path)["revision"], updated["revision"]);
    }
    let result = api.get("search/?q=TitleMatch&limit=0");
    assert_eq!(result["tasks"], json!([]));
    for module in ["articles", "scripts", "resources", "customers"] {
        assert_eq!(result[module].as_array().unwrap().len(), 1);
    }
    for q in ["BodyOnly", "%25"] {
        assert!(api
            .get(&format!("search/?q={q}"))
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == &json!([])));
    }
}

fn libraries_and_facets(api: &Api) {
    let script = api.post(
        "scripts",
        json!({"title":"Oracle script","db_type":"Oracle","content":"select 1;"}),
    );
    let path = format!("scripts/{}", script["id"]);
    let page = api.get("scripts/?page_size=500");
    assert_eq!(page["page_size"], 200);
    assert!(page["items"][0].get("content").is_none());
    assert_eq!(api.get(&path)["content"], "select 1;");
    let edited = api
        .request(
            "PUT",
            &path,
            json!({"content":"select 2;"}),
            script["revision"].as_i64(),
        )
        .unwrap();
    assert_eq!(edited["version"], 2);
    assert_eq!(api.get(&path)["versions"][0]["version"], 1);
    assert_eq!(
        api.get(&format!("{path}/versions/1"))["content"],
        "select 1;"
    );
    api.post(&format!("{path}/view"), Value::Null);
    assert!(!api
        .get("scripts/recent-views")
        .as_array()
        .unwrap()
        .is_empty());
    for title in [
        "Oracle 正式参数",
        "Oracle RAC11g 正式参数",
        "optimize trace 分析",
    ] {
        api.post(
            "articles",
            json!({"title":title,"wb_db":"Oracle","content":"article body"}),
        );
    }
    let articles = api.get("articles/?keyword=rac");
    assert_eq!(articles["total"], 1);
    assert!(articles["items"][0].get("content").is_none());
    assert_eq!(api.get("articles/?keyword=ora")["total"], 2);
    let distribution = api.get("dashboard/database-distribution");
    assert!(distribution
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["name"] == "Oracle" && r["count"] == 4));
    assert_eq!(api.get("resources/facets")["total"], 0);
    for kind in ["安装包", "安装包", "软件工具"] {
        api.post(
            "resources",
            json!({"name":kind,"kind":kind,"wb_db":"Oracle"}),
        );
    }
    assert_eq!(api.get("resources/facets")["total"], 3);
    let page = api.get("resources/?wb_db=Oracle&kind=安装包&page_size=1");
    assert_eq!(page["total"], 2);
    assert_eq!(page["pages"], 2);
}

fn customer_pages(api: &Api) {
    for (name, status) in [
        ("Zulu", "活跃"),
        ("Alpha", "进行中"),
        ("beta", "活跃"),
        ("Aardvark", "已结束"),
        ("alpha", "活跃"),
        ("Abacus", "已暂停"),
    ] {
        api.post("customers", json!({"name":name,"status":status}));
    }
    let mut names = Vec::new();
    for page in 1..=3 {
        names.extend(fields(
            &api.get(&format!("customers/?page_size=2&page={page}"))["items"],
            "name",
        ));
    }
    assert_eq!(
        names,
        ["alpha", "beta", "Zulu", "Alpha", "Abacus", "Aardvark"]
    );
}
