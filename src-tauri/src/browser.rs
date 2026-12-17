//! 本机浏览器适配层。业务读写、会话校验、版本检查和审计复用桌面命令。
use crate::{
    account, customers, dashboard,
    desktop_db::{Caller, CommandError, Result, Workspace},
    libraries::{self, Library},
    native_runtime, resources, search, tasks,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::Read,
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager, Url};
use tiny_http::{Header, Request, Response, Server};

pub struct Service {
    pub origin: String,
    token: String,
    running: Arc<AtomicBool>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}
impl Service {
    pub fn launch_url(&self) -> String {
        format!("{}/#desktop={}", self.origin, self.token)
    }
    pub fn start(app: AppHandle) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|_| CommandError::new(503, "无法启动本机浏览器服务。"))?;
        let host = listener
            .local_addr()
            .map_err(|_| CommandError::storage())?
            .to_string();
        let server =
            Arc::new(Server::from_listener(listener, None).map_err(|_| CommandError::storage())?);
        let service = Self {
            origin: format!("http://{host}"),
            token: hex::encode(crate::native_crypto::random(32)),
            running: Arc::new(AtomicBool::new(true)),
        };
        for _ in 0..4 {
            let (server, app, host, token, running) = (
                server.clone(),
                app.clone(),
                host.clone(),
                service.token.clone(),
                service.running.clone(),
            );
            std::thread::Builder::new()
                .name("workbench-http".into())
                .spawn(move || {
                    while running.load(Ordering::Acquire) {
                        let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(200))
                        else {
                            continue;
                        };
                        if !running.load(Ordering::Acquire) {
                            break;
                        }
                        let response =
                            handle(&app, &mut req, &host, &token).unwrap_or_else(|error| {
                                let status = error.status;
                                json_response(json!({"error":error})).with_status_code(status)
                            });
                        let _ = req.respond(
                            response
                                .with_header(header("Cache-Control", "no-store"))
                                .with_header(header("X-Content-Type-Options", "nosniff"))
                                .with_header(header("Referrer-Policy", "no-referrer")),
                        );
                    }
                })
                .map_err(|_| CommandError::storage())?;
        }
        Ok(service)
    }
}
fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}
fn get<'a>(r: &'a Request, name: &'static str) -> Option<&'a str> {
    r.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}
type Reply = Response<std::io::Cursor<Vec<u8>>>;
fn json_response(value: Value) -> Reply {
    Response::from_data(value.to_string().into_bytes())
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
}
fn invalid() -> CommandError {
    CommandError::new(422, "请求参数无效，请检查后重试。")
}
fn decode<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| invalid())
}
fn not_found() -> CommandError {
    CommandError::new(404, "请求的内容不存在。")
}
fn checked_url(r: &Request, host: &str, token: &str) -> Result<Url> {
    let origin = format!("http://{host}");
    if get(r, "Host") != Some(host)
        || get(r, "Origin").is_some_and(|v| v != origin)
        || !r.url().starts_with('/')
        || r.url().starts_with("//")
    {
        return Err(CommandError::new(403, "请求来源无效。"));
    }
    let url = Url::parse(&format!("{origin}{}", r.url())).map_err(|_| invalid())?;
    if url.path().starts_with("/api/") {
        use subtle::ConstantTimeEq;
        if !bool::from(
            token
                .as_bytes()
                .ct_eq(get(r, "X-DBA-Desktop-Token").unwrap_or_default().as_bytes()),
        ) {
            return Err(CommandError::new(401, "请从工作台重新打开浏览器。"));
        }
        if r.method() != &tiny_http::Method::Get
            && (get(r, "Origin") != Some(origin.as_str())
                || get(r, "X-CSRF-Token").unwrap_or_default().is_empty())
        {
            return Err(CommandError::new(403, "请求校验失败，请重新打开工作台。"));
        }
    }
    Ok(url)
}
fn handle(app: &AppHandle, r: &mut Request, host: &str, token: &str) -> Result<Reply> {
    let method = r.method().as_str().to_string();
    let url = checked_url(r, host, token)?;
    if !url.path().starts_with("/api/") {
        if method != "GET" {
            return Err(not_found());
        }
        let path = match url.path() {
            "/" | "/articles" | "/scripts" | "/tasks" | "/customers" | "/resources" | "/vault" => {
                "index.html"
            }
            path => path.strip_prefix("/app-assets/").ok_or_else(not_found)?,
        };
        let asset = app
            .asset_resolver()
            .get(path.into())
            .ok_or_else(not_found)?;
        let bytes = if path == "index.html" {
            String::from_utf8(asset.bytes.to_vec())
                .map_err(|_| CommandError::storage())?
                .replacen(
                    "<head>",
                    "<head><meta name=\"dba-browser\" content=\"local\">",
                    1,
                )
                .into_bytes()
        } else {
            asset.bytes.to_vec()
        };
        return Ok(Response::from_data(bytes).with_header(header("Content-Type",&asset.mime_type)).with_header(header("Content-Security-Policy","default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: http://127.0.0.1:*; frame-src http://127.0.0.1:*; connect-src 'self' http://127.0.0.1:*; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")));
    }
    let revision = get(r, "If-Match")
        .map(|s| s.parse::<i64>().map_err(|_| invalid()))
        .transpose()?;
    let csrf = get(r, "X-CSRF-Token").unwrap_or_default().to_owned();
    let vault = get(r, "X-DBA-Vault-Token").unwrap_or_default().to_owned();
    let mut buf = Vec::new();
    const MAX: u64 = 96 * 1024 * 1024;
    r.as_reader()
        .take(MAX + 1)
        .read_to_end(&mut buf)
        .map_err(|_| invalid())?;
    if buf.len() as u64 > MAX {
        return Err(CommandError::new(413, "请求内容过大。"));
    }
    let body = if buf.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&buf).map_err(|_| invalid())?
    };
    let result =
        tauri::async_runtime::block_on(route(app, url, method, body, revision, csrf, vault))?;
    Ok(json_response(result))
}
async fn route(
    app: &AppHandle,
    url: Url,
    method: String,
    body: Value,
    revision: Option<i64>,
    csrf: String,
    vault: String,
) -> Result<Value> {
    let ws = app.state::<Workspace>();
    let c = Caller::Browser;
    let q = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
    let param = |key: &str| q.get(key).map(String::as_str).unwrap_or_default();
    let number = |key: &str, default: i64| {
        q.get(key)
            .map(|s| s.parse::<i64>().map_err(|_| invalid()))
            .unwrap_or(Ok(default))
    };
    let id = |s: &str| s.parse::<i64>().map_err(|_| invalid());
    let rev = || revision.ok_or_else(|| CommandError::new(428, "缺少记录版本，请刷新后重试。"));
    let parts = url
        .path()
        .trim_end_matches('/')
        .split('/')
        .skip(2)
        .collect::<Vec<_>>();
    let library = || match parts.first().copied() {
        Some("scripts") => Ok(Library::Scripts),
        Some("articles") => Ok(Library::Articles),
        _ => Err(not_found()),
    };
    let filter = || -> Result<Value> {
        let scripts = parts[0] == "scripts";
        Ok(json!({
            "page": number("page", 1)?,
            "pageSize": number("page_size", 20)?,
            "keyword": param("keyword"),
            "status": param("status"),
            "priority": param("priority"),
            "archived": param("archived") == "1",
            "overdue": param("overdue") == "1",
            "kind": param("kind"),
            "category": param(if scripts { "wb_type" } else { "category" }),
            "tag": param("tag"),
            "wbDb": param("wb_db"),
            "database": param(if scripts { "db_type" } else { "wb_db" }),
            "favoriteOnly": param("favorite_only") == "1",
            "autoPin": scripts && param("auto_pin") == "1",
            "locateId": q.get("locate_id").map(|v| id(v)).transpose()?,
        }))
    };
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["auth", "status"]) => account::account_status(c, ws).await,
        ("GET", ["vault", "profile"]) => account::vault_profile(c, ws).await,
        ("GET", ["dashboard", "stats"]) => Ok(json!(dashboard::dashboard_stats(c, ws).await?)),
        ("GET", ["dashboard", "recent-tasks"]) => {
            Ok(json!(dashboard::dashboard_recent_tasks(c, ws).await?))
        }
        ("GET", ["dashboard", "database-distribution"]) => Ok(json!(
            dashboard::dashboard_database_distribution(c, ws).await?
        )),
        ("GET", ["search"]) => {
            search::global_search(c, ws, param("q").to_owned(), number("limit", 10)?).await
        }
        ("GET", ["resources", "facets"]) => resources::resources_facets(c, ws).await,
        ("GET", ["scripts" | "articles", "facets"]) => {
            libraries::library_facets(c, ws, library()?).await
        }
        ("GET", ["scripts", "recent-views"]) => libraries::script_recent_views(c, ws).await,
        ("GET", ["scripts", key, "versions", v]) => {
            libraries::script_version(c, ws, id(key)?, id(v)?).await
        }
        ("POST", ["scripts", key, "view"]) => {
            libraries::script_record_view(c, ws, id(key)?, csrf).await?;
            Ok(Value::Null)
        }
        ("GET", ["tasks"]) => Ok(json!(tasks::tasks_list(c, ws, decode(filter()?)?).await?)),
        ("GET", ["tasks", key]) => Ok(json!(tasks::tasks_detail(c, ws, id(key)?).await?)),
        ("POST", ["tasks"]) => Ok(json!(
            tasks::tasks_create(c, ws, decode(body)?, csrf).await?
        )),
        ("PUT", ["tasks", key]) => Ok(json!(
            tasks::tasks_update(c, ws, id(key)?, rev()?, decode(body)?, csrf).await?
        )),
        ("DELETE", ["tasks", key]) => {
            tasks::tasks_delete(c, ws, id(key)?, rev()?, csrf).await?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["customers"]) => customers::customers_list(c, ws, decode(filter()?)?).await,
        ("GET", ["customers", key]) => customers::customers_detail(c, ws, id(key)?).await,
        ("POST", ["customers"]) => customers::customers_create(c, ws, decode(body)?, csrf).await,
        ("PUT", ["customers", key]) => {
            customers::customers_update(c, ws, id(key)?, rev()?, decode(body)?, csrf).await
        }
        ("DELETE", ["customers", key]) => {
            customers::customers_delete(c, ws, id(key)?, rev()?, csrf).await?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["resources"]) => resources::resources_list(c, ws, decode(filter()?)?).await,
        ("GET", ["resources", key]) => resources::resources_detail(c, ws, id(key)?).await,
        ("POST", ["resources"]) => resources::resources_create(c, ws, decode(body)?, csrf).await,
        ("PUT", ["resources", key]) => {
            resources::resources_update(c, ws, id(key)?, rev()?, decode(body)?, csrf).await
        }
        ("DELETE", ["resources", key]) => {
            resources::resources_delete(c, ws, id(key)?, rev()?, csrf).await?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["scripts" | "articles"]) => {
            libraries::library_list(c, ws, library()?, decode(filter()?)?).await
        }
        ("GET", ["scripts" | "articles", key]) => {
            libraries::library_detail(c, ws, library()?, id(key)?).await
        }
        ("POST", ["scripts" | "articles"]) => {
            libraries::library_create(c, ws, library()?, decode(body)?, csrf).await
        }
        ("PUT", ["scripts" | "articles", key]) => {
            libraries::library_update(c, ws, library()?, id(key)?, rev()?, decode(body)?, csrf)
                .await
        }
        ("DELETE", ["scripts" | "articles", key]) => {
            libraries::library_delete(c, ws, library()?, id(key)?, rev()?, csrf).await?;
            Ok(json!({"ok":true}))
        }
        _ => {
            native_runtime::native_request(
                c,
                ws,
                app.state(),
                format!(
                    "{}{}",
                    url.path(),
                    url.query().map(|s| format!("?{s}")).unwrap_or_default()
                ),
                method,
                Some(body),
                revision,
                csrf,
                vault,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_http::{Method, TestRequest};
    const HOST: &str = "127.0.0.1:32123";
    fn request() -> TestRequest {
        TestRequest::new()
            .with_path("/api/tasks/")
            .with_header(header("Host", HOST))
    }
    #[test]
    fn checks_browser_service_and_request_origin() {
        let send = |req: TestRequest| checked_url(&req.into(), HOST, "test-only");
        assert_eq!(send(request()).unwrap_err().status, 401);
        let authorized = || request().with_header(header("X-DBA-Desktop-Token", "test-only"));
        assert!(send(authorized()).is_ok());
        assert_eq!(
            send(authorized().with_header(header("Origin", "https://example.invalid")))
                .unwrap_err()
                .status,
            403
        );
        let write = || {
            authorized()
                .with_method(Method::Post)
                .with_header(header("Origin", &format!("http://{HOST}")))
        };
        assert_eq!(send(write()).unwrap_err().status, 403);
        assert!(send(write().with_header(header("X-CSRF-Token", "test-csrf"))).is_ok());
        assert!(send(TestRequest::new().with_header(header("Host", "localhost"))).is_err());
    }
}

#[cfg(test)]
mod contract_tests;
