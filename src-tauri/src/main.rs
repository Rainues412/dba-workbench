#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod customers;
mod dashboard;
mod desktop_db;
mod libraries;
mod migrations;
mod notifications;
mod native_backups;
mod native_crypto;
mod native_files;
mod native_recovery;
mod native_runtime;
mod native_settings;
#[cfg(test)]
mod native_tests;
mod native_vault;
mod native_windows;
mod resources;
mod search;
mod tasks;
mod window_visibility;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

fn open_external(url: &Url) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    if matches!(url.scheme(), "http" | "https") {
        let target: Vec<u16> = url.as_str().encode_utf16().chain([0]).collect();
        // Ask the Windows URL handler to open the link outside this privileged WebView.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }
}

fn close_to_tray(settings: Option<&Path>) -> bool {
    settings
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|contents| serde_json::from_str::<serde_json::Value>(&contents).ok())
        .and_then(|settings| settings.get("close_to_tray")?.as_bool())
        .unwrap_or(true)
}

fn show_native(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.url().is_ok_and(|url| {
            url.host_str() == Some("dba.localhost") && url.query() != Some("idle=1")
        }) {
            window_visibility::request_show(app);
            return;
        }
        let _ = window_visibility::prepare(&window, true);
        let _ = window.navigate(Url::parse("http://dba.localhost/").unwrap());
        window_visibility::watch_startup(window);
    }
}
fn open_workbench(app: &tauri::AppHandle) {
    if app.try_state::<native_runtime::NativeRuntime>().is_none() {
        window_visibility::request_show(app);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let browser = {
            let runtime = app.state::<native_runtime::NativeRuntime>();
            let mut state = runtime.0.blocking_lock();
            let native_runtime::RuntimeData {
                settings, files, ..
            } = &mut *state;
            if settings.load().is_ok_and(|options| options.browser_enabled) {
                match settings
                    .ensure_component()
                    .and_then(|_| settings.start_service(files))
                    .and_then(|_| settings.open_browser())
                {
                    Ok(()) => {
                        settings.active_browser = true;
                        true
                    }
                    Err(error) => {
                        settings.last_error = Some(error.to_string());
                        false
                    }
                }
            } else {
                settings.browser = None;
                settings.browser_url = None;
                settings.active_browser = false;
                false
            }
        };
        if !browser {
            show_native(&app);
        } else if let Some(window) = app.get_webview_window("main") {
            let _ = window_visibility::prepare(&window, false);
            let _ = window.hide();
            let _ = window.navigate(Url::parse("http://dba.localhost/?idle=1").unwrap());
        }
    });
}

fn main() {
    if let Some(code) = native_recovery::run_cli() {
        std::process::exit(code);
    }
    let arguments: Vec<_> = env::args().collect();
    if let Some(index) = arguments.iter().position(|arg| arg == "--source-root") {
        let source = arguments
            .get(index + 1)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.join("server/main.py").is_file())
            .expect("--source-root must point to a workbench checkout");
        for (name, path) in [
            ("DBA_NATIVE_SOURCE_ROOT", source.clone()),
            ("DBA_TAURI_DATA_DIR", source.join("server")),
            ("DBA_TAURI_WEBVIEW", source.join(".runtime/webview")),
            (
                "DBA_TAURI_DESKTOP_SETTINGS",
                source.join(".runtime/desktop-settings.json"),
            ),
            (
                "DBA_LOCAL_CAPABILITIES_FILE",
                source.join(".runtime/local-capabilities.json"),
            ),
        ] {
            env::set_var(name, path);
        }
    }
    let identity: Vec<u16> = "DBAWorkbench.Desktop".encode_utf16().chain([0]).collect();
    unsafe {
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(identity.as_ptr());
    }
    let mut builder = tauri::Builder::default().register_uri_scheme_protocol("dba",|context,request| {
        if request.uri().query()==Some("idle=1") {
            return tauri::http::Response::builder().header("Content-Type","text/html").body(b"<!doctype html><title>DBA Workbench</title>".to_vec()).unwrap();
        }
        let path=request.uri().path().trim_start_matches('/');
        let path=path.strip_prefix("app-assets/").unwrap_or(path);
        let path=if path.is_empty()||!path.rsplit('/').next().unwrap_or("").contains('.') {"index.html"}else{path};
        match context.app_handle().asset_resolver().get(path.into()) {
            Some(asset)=>tauri::http::Response::builder().header("Content-Type",asset.mime_type).header("Content-Security-Policy","default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: http://127.0.0.1:*; frame-src http://127.0.0.1:*; connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:*; object-src 'none'; base-uri 'none'").body(asset.bytes).unwrap(),
            None=>tauri::http::Response::builder().status(404).body(Vec::new()).unwrap(),
        }
    });
    if env::var_os("DBA_TAURI_PORT").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--on-logon") {
                open_workbench(app);
            }
        }));
    }
    builder
        .setup(|app| {
            let data_dir = env::var_os("DBA_TAURI_DATA_DIR")
                .or_else(|| env::var_os("DBA_TAURI_DEV_DATA_DIR"))
                .or_else(|| env::var_os("DBA_DATA_DIR"))
                .or_else(|| env::var_os("LOCALAPPDATA").map(|root|PathBuf::from(root).join("DBA Workbench/data").into_os_string()))
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| io::Error::other("请从工作台启动入口指定数据目录"))?;
            let db_path = data_dir.join("workspace.db");
            migrations::migrate(&db_path)?;
            let source_port = env::var("DBA_TAURI_PORT")
                .ok()
                .map(|port| port.parse::<u16>())
                .transpose()?;
            let native=source_port.is_none()&&env::var_os("DBA_TAURI_DEV_DESKTOP_TOKEN").is_none();
            let (mut url, token) = if native {
                (Url::parse("http://dba.localhost/")?,native_runtime::create_session(&db_path).map_err(|error|io::Error::other(format!("{error:?}")))?)
            } else if let Some(port) = source_port {
                (
                    Url::parse(&format!("http://127.0.0.1:{port}/"))?,
                    env::var("DBA_TAURI_DESKTOP_TOKEN")?,
                )
            } else {
                let url = app
                    .config()
                    .build
                    .dev_url
                    .clone()
                    .ok_or_else(|| io::Error::other("缺少迁移预览地址"))?;
                (url, env::var("DBA_TAURI_DEV_DESKTOP_TOKEN")?)
            };
            app.manage(desktop_db::Workspace {
                path: db_path.clone(),
                origin: url.clone(),
                native_session:native.then_some(token.clone()),
            });
            if native {
                let mut state=native_runtime::RuntimeData::new(db_path.clone()).map_err(|error|io::Error::other(format!("{error:?}")))?;
                state.settings.app=Some(app.handle().clone());
                app.manage(native_runtime::NativeRuntime(std::sync::Arc::new(tauri::async_runtime::Mutex::new(state))));
            }
            let origin = url.origin();
            url.set_fragment(Some(&format!("desktop={token}")));

            let open = MenuItem::with_id(app, "open", "打开工作台", true, None::<&str>)?;
            let exit = MenuItem::with_id(app, "exit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &exit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("DBA 工作台")
                .show_menu_on_left_click(false)
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => open_workbench(app),
                    "exit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        open_workbench(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            let mut config = app.config().app.windows[0].clone();
            let native_options=if native {app.state::<native_runtime::NativeRuntime>().0.blocking_lock().settings.load().unwrap_or_default()}else{native_settings::Options::default()};
            config.url = if native{WebviewUrl::CustomProtocol(Url::parse(if native_options.browser_enabled{"dba://localhost/?idle=1"}else{"dba://localhost/"})?)}else{WebviewUrl::External(url)};
            config.visible = false;
            let show_when_ready = if native{!native_options.silent_start||env::args().any(|arg|arg=="--show-window")}else{env::var("DBA_TAURI_SILENT").as_deref() != Ok("1")};
            let profile = env::var_os("DBA_TAURI_WEBVIEW")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("webview"));
            let settings = env::var_os("DBA_TAURI_DESKTOP_SETTINGS").map(PathBuf::from).or_else(||native.then(||data_dir.join("desktop-settings.json")));
            let mut window_builder = WebviewWindowBuilder::from_config(app, &config)?;
            if native {window_builder=window_builder.initialization_script("window.__DBA_NATIVE__=true;");}
            let window = window_builder
                .data_directory(profile)
                .on_navigation(move |url| url.origin() == origin)
                .on_new_window(|url, _| {
                    open_external(&url);
                    NewWindowResponse::Deny
                })
                .build()?;
            window_visibility::prepare(&window, show_when_ready&&!native_options.browser_enabled)?;
            if let Some(port) = source_port {
                window_visibility::register(&window, port)?;
            }
            if !native_options.browser_enabled{window_visibility::watch_startup(window.clone());}
            if native&&native_options.browser_enabled {
                let app=app.handle().clone();
                std::thread::spawn(move||{
                    let result={let runtime=app.state::<native_runtime::NativeRuntime>();let mut state=runtime.0.blocking_lock();let native_runtime::RuntimeData{settings,files,..}=&mut *state;
                        settings.ensure_component().and_then(|_|settings.start_service(files)).and_then(|_|{settings.active_browser=true;if show_when_ready{settings.open_browser()}else{Ok(())}})};
                    if let Err(error)=result{{let runtime=app.state::<native_runtime::NativeRuntime>();let mut state=runtime.0.blocking_lock();state.settings.last_error=Some(error.to_string());state.settings.active_browser=false;}show_native(&app);}
                });
            }
            if native {
                let runtime=app.state::<native_runtime::NativeRuntime>().0.clone();let path=db_path.clone();
                notifications::start(app.handle().clone(), db_path.clone());
                std::thread::spawn(move||loop{
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    let state=runtime.blocking_lock();
                    if let Ok(mut conn)=rusqlite::Connection::open(&path){let _=conn.busy_timeout(std::time::Duration::from_secs(5));if let Ok(tx)=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate){let users=desktop_db::query_rows(&tx,"SELECT p.user_id FROM vault_profiles p JOIN users u ON u.id=p.user_id WHERE u.is_active=1",[]).unwrap_or_default();for user in users {if let Some(user)=user["user_id"].as_i64(){let _=native_backups::scheduled(&tx,&state.root,user,false);}}let _=tx.commit();}}
                });
            }
            let workbench = window.clone();
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    if !close_to_tray(settings.as_deref()) {
                        workbench.app_handle().exit(0);
                        return;
                    }
                    if window_visibility::prepare(&workbench, false).is_ok() {
                        let _ = workbench.hide();
                        // Reload while hidden to release page memory and unlocked keys.
                        if workbench.reload().is_err() {
                            workbench.app_handle().exit(1);
                        }
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            dashboard::dashboard_stats,
            dashboard::dashboard_recent_tasks,
            dashboard::dashboard_database_distribution,
            tasks::tasks_list,
            tasks::tasks_detail,
            tasks::tasks_create,
            tasks::tasks_update,
            tasks::tasks_delete,
            resources::resources_list,
            resources::resources_facets,
            resources::resources_detail,
            resources::resources_create,
            resources::resources_update,
            resources::resources_delete,
            customers::customers_list,
            customers::customers_detail,
            customers::customers_create,
            customers::customers_update,
            customers::customers_delete,
            libraries::library_list,
            libraries::library_facets,
            libraries::library_detail,
            libraries::library_create,
            libraries::library_update,
            libraries::library_delete,
            libraries::script_recent_views,
            libraries::script_record_view,
            libraries::script_version,
            search::global_search,
            window_visibility::desktop_painted,
            account::account_status,
            account::vault_profile,
            native_runtime::native_request,
        ])
        .run({
            let mut context=tauri::generate_context!();
            let root=env::var_os("DBA_TAURI_DATA_DIR").or_else(||env::var_os("DBA_TAURI_DEV_DATA_DIR")).or_else(||env::var_os("DBA_DATA_DIR")).map(PathBuf::from)
                .or_else(||env::var_os("LOCALAPPDATA").map(|root|PathBuf::from(root).join("DBA Workbench/data")));
            if let Some(root)=root{let root=fs::canonicalize(&root).unwrap_or(root);let identity=root.to_string_lossy().trim_start_matches("\\\\?\\").trim_end_matches(['\\','/']).to_lowercase();context.config_mut().identifier=format!("com.dba-workbench.desktop.{}",&native_crypto::digest(identity)[..16]);}
            context
        })
        .expect("failed to start the DBA Workbench migration preview");
}
