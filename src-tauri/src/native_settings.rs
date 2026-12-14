use crate::{
    desktop_db::{CommandError, Result},
    native_crypto as crypto,
    native_files::Files,
    native_runtime::RuntimeData,
    native_windows as windows,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub silent_start: bool,
    pub close_to_tray: bool,
    pub browser_enabled: bool,
    pub browser_path: String,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            silent_start: false,
            close_to_tray: true,
            browser_enabled: false,
            browser_path: String::new(),
        }
    }
}
pub struct Settings {
    pub path: PathBuf,
    pub app: Option<tauri::AppHandle>,
    pub browser: Option<crate::browser::Service>,
    pub active_browser: bool,
    pub last_error: Option<String>,
    selected_browsers: std::collections::HashSet<PathBuf>,
}
fn io_error(_: impl std::fmt::Display) -> CommandError {
    CommandError::storage()
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
const STARTUP_RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const STARTUP_APPROVAL_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const STARTUP_APPROVAL_ENABLED: [u8; 12] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn startup_disabled(approval: Option<&[u8]>) -> bool {
    match approval {
        None => false,
        Some(value) => match value.first() {
            Some(2 | 6) => false,
            Some(3 | 7) => true,
            _ => value.iter().skip(4).any(|byte| *byte != 0),
        },
    }
}

fn registry_value(
    key: &str,
    name: &str,
    hive: windows_sys::Win32::System::Registry::HKEY,
) -> Result<Option<(u32, Vec<u8>)>> {
    use windows_sys::Win32::System::Registry::*;
    let mut handle = std::ptr::null_mut();
    let result = unsafe { RegOpenKeyExW(hive, wide(key).as_ptr(), 0, KEY_READ, &mut handle) };
    if result == 2 {
        return Ok(None);
    }
    if result != 0 {
        return Err(CommandError::new(503, "无法读取 Windows 启动设置。"));
    }
    let mut kind = 0;
    let mut bytes = 0;
    let status = unsafe {
        RegQueryValueExW(
            handle,
            wide(name).as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    if status == 2 {
        unsafe { RegCloseKey(handle) };
        return Ok(None);
    }
    if status != 0 || bytes > 32768 {
        unsafe { RegCloseKey(handle) };
        return Err(CommandError::new(503, "Windows 注册表项格式不正确。"));
    }
    let mut value = vec![0u8; bytes as usize];
    let status = unsafe {
        RegQueryValueExW(
            handle,
            wide(name).as_ptr(),
            std::ptr::null(),
            &mut kind,
            value.as_mut_ptr(),
            &mut bytes,
        )
    };
    unsafe { RegCloseKey(handle) };
    if status != 0 {
        return Err(CommandError::storage());
    }
    value.truncate(bytes as usize);
    Ok(Some((kind, value)))
}
fn registry_read(
    key: &str,
    name: &str,
    hive: windows_sys::Win32::System::Registry::HKEY,
) -> Result<Option<String>> {
    let Some((kind, bytes)) = registry_value(key, name, hive)? else {
        return Ok(None);
    };
    if kind != windows_sys::Win32::System::Registry::REG_SZ || bytes.len() % 2 != 0 {
        return Err(CommandError::new(503, "Windows 注册表项格式不正确。"));
    }
    let value: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    Ok(Some(String::from_utf16_lossy(&value)))
}
fn registry_write(key: &str, name: &str, kind: u32, value: Option<&[u8]>) -> Result<()> {
    use windows_sys::Win32::System::Registry::*;
    let mut handle = std::ptr::null_mut();
    let status = unsafe {
        if value.is_some() {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        } else {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut handle,
            )
        }
    };
    if status == 2 && value.is_none() {
        return Ok(());
    }
    if status != 0 {
        return Err(CommandError::new(503, "无法保存 Windows 启动设置。"));
    }
    let status = unsafe {
        if let Some(bytes) = value {
            RegSetValueExW(
                handle,
                wide(name).as_ptr(),
                0,
                kind,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        } else {
            RegDeleteValueW(handle, wide(name).as_ptr())
        }
    };
    unsafe { RegCloseKey(handle) };
    if status != 0 && !(status == 2 && value.is_none()) {
        return Err(CommandError::new(503, "无法保存 Windows 启动设置。"));
    }
    Ok(())
}
impl Settings {
    pub fn new(root: &Path) -> Self {
        Self {
            path: std::env::var_os("DBA_TAURI_DESKTOP_SETTINGS")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("desktop-settings.json")),
            app: None,
            browser: None,
            active_browser: false,
            last_error: None,
            selected_browsers: Default::default(),
        }
    }
    pub fn load(&self) -> Result<Options> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| CommandError::new(503, "窗口与启动设置格式不正确，请检查配置文件。")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Options::default()),
            Err(error) => Err(io_error(error)),
        }
    }
    fn startup(&self) -> Result<(String, String)> {
        let exe = std::env::current_exe().map_err(io_error)?;
        let name = if let Some(root) = std::env::var_os("DBA_NATIVE_SOURCE_ROOT") {
            format!(
                "DBAWorkbench.Source.{}",
                &crypto::digest(root.to_string_lossy().to_lowercase())[..12]
            )
        } else {
            "DBAWorkbench".into()
        };
        let exe = exe.to_string_lossy();
        let mut command = if exe.contains([' ', '\t']) {
            format!("\"{exe}\" --on-logon")
        } else {
            format!("{exe} --on-logon")
        };
        if let Some(root) = std::env::var_os("DBA_NATIVE_SOURCE_ROOT") {
            let root = root.to_string_lossy();
            command.push_str(&format!(
                " --source-root {}",
                if root.contains([' ', '\t']) {
                    format!("\"{root}\"")
                } else {
                    root.into_owned()
                }
            ));
        }
        Ok((name, command))
    }
    fn registration(&self) -> Result<Option<String>> {
        use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
        registry_read(STARTUP_RUN_KEY, &self.startup()?.0, HKEY_CURRENT_USER)
    }
    fn approval(&self) -> Result<Option<Vec<u8>>> {
        use windows_sys::Win32::System::Registry::*;
        let Some((kind, value)) =
            registry_value(STARTUP_APPROVAL_KEY, &self.startup()?.0, HKEY_CURRENT_USER)?
        else {
            return Ok(None);
        };
        if kind != REG_BINARY || value.len() != 12 {
            return Err(CommandError::new(
                503,
                "Windows 自启状态格式不正确，请在启动应用中核对。",
            ));
        }
        Ok(Some(value))
    }
    fn register(&self, value: Option<&str>, approval: Option<&[u8]>) -> Result<()> {
        use windows_sys::Win32::System::Registry::*;
        let name = self.startup()?.0;
        let bytes = value.map(|text| {
            wide(text)
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        });
        registry_write(STARTUP_RUN_KEY, &name, REG_SZ, bytes.as_deref())?;
        registry_write(STARTUP_APPROVAL_KEY, &name, REG_BINARY, approval)?;
        if self.registration()?.as_deref() != value || self.approval()?.as_deref() != approval {
            return Err(CommandError::new(503, "无法确认 Windows 启动设置已保存。"));
        }
        Ok(())
    }
    pub fn read(&self) -> Result<Value> {
        let options = self.load()?;
        let registration = self.registration()?;
        let approval = self.approval()?;
        let command = self.startup()?.1;
        let mut result = serde_json::to_value(&options).map_err(io_error)?;
        let revision = u64::from_str_radix(
            &crypto::digest(
                serde_json::to_vec(&json!([result, registration, command, approval]))
                    .map_err(io_error)?,
            )[..12],
            16,
        )
        .map_err(io_error)?
            + 1;
        result["auto_start"] = json!(
            registration.as_deref() == Some(&command) && !startup_disabled(approval.as_deref())
        );
        result["startup_conflict"] = json!(registration
            .as_deref()
            .is_some_and(|value| value != command));
        result["native_window"] = json!(!self.active_browser);
        result["revision"] = json!(revision);
        result["browser_error"] = json!(self.last_error);
        result["supports_browser_mode"] = json!(true);
        Ok(result)
    }
    pub fn update(
        &mut self,
        changes: &Value,
        revision: Option<i64>,
        files: &mut Files,
    ) -> Result<Value> {
        let before = self.read()?;
        if revision.is_none() {
            return Err(CommandError::new(428, "缺少记录版本，请刷新后重试。"));
        }
        if before["revision"].as_i64() != revision {
            return Err(CommandError::new(409, "设置已发生变化，请重新读取后再试。"));
        }
        let values = changes
            .as_object()
            .ok_or_else(|| crypto::error("设置无效。"))?;
        for (key, value) in values {
            if ![
                "auto_start",
                "silent_start",
                "close_to_tray",
                "browser_enabled",
                "browser_path",
            ]
            .contains(&key.as_str())
                || (key != "browser_path" && !value.is_boolean())
                || (key == "browser_path" && !value.is_string())
            {
                return Err(crypto::error("设置格式不正确。"));
            }
        }
        if before["startup_conflict"] == true && values.contains_key("auto_start") {
            return Err(CommandError::new(
                409,
                "启动项指向其他位置，请先在 Windows 中核对。",
            ));
        }
        let mut options = self.load()?;
        if let Some(value) = changes["silent_start"].as_bool() {
            options.silent_start = value;
        }
        if let Some(value) = changes["close_to_tray"].as_bool() {
            options.close_to_tray = value;
        }
        if let Some(value) = changes["browser_path"].as_str() {
            if value.len() > 4096 {
                return Err(crypto::error("浏览器路径过长。"));
            }
            if !value.is_empty()
                && (!Path::new(value).is_absolute()
                    || !Path::new(value).is_file()
                    || Path::new(value)
                        .extension()
                        .is_none_or(|ext| ext.to_string_lossy().to_lowercase() != "exe"))
            {
                return Err(crypto::error("请选择有效的浏览器程序。"));
            }
            if !value.is_empty()
                && value != options.browser_path
                && !self.selected_browsers.contains(Path::new(value))
                && !browsers()
                    .iter()
                    .any(|browser| browser["path"].as_str() == Some(value))
            {
                return Err(crypto::error("请从浏览器列表或文件选择窗口选择浏览器。"));
            }
            options.browser_path = value.into();
        }
        if let Some(value) = changes["browser_enabled"].as_bool() {
            if value && !options.browser_enabled {
                self.start_service(files)?;
            }
            options.browser_enabled = value;
        }
        let old = self.registration()?;
        let old_approval = self.approval()?;
        let temporary = self
            .path
            .with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        crypto::write_new(&temporary, &serde_json::to_vec(&options).map_err(io_error)?)?;
        if let Some(enabled) = changes["auto_start"].as_bool() {
            let command = self.startup()?.1;
            if let Err(error) = self.register(
                enabled.then_some(command.as_str()),
                enabled.then_some(STARTUP_APPROVAL_ENABLED.as_slice()),
            ) {
                let restored = self.register(old.as_deref(), old_approval.as_deref());
                let _ = fs::remove_file(&temporary);
                if restored.is_err() {
                    return Err(CommandError::new(
                        503,
                        "自启设置保存及恢复失败，请在 Windows 启动应用中核对。",
                    ));
                }
                return Err(error);
            }
        }
        if fs::rename(&temporary, &self.path).is_err() {
            if values.contains_key("auto_start")
                && self
                    .register(old.as_deref(), old_approval.as_deref())
                    .is_err()
            {
                let _ = fs::remove_file(&temporary);
                return Err(CommandError::new(
                    503,
                    "设置保存失败，原自启状态未能恢复，请在 Windows 启动应用中核对。",
                ));
            }
            let _ = fs::remove_file(&temporary);
            return Err(CommandError::new(503, "设置保存失败，请检查本机权限。"));
        }
        self.last_error = None;
        self.read()
    }
    pub fn start_service(&mut self, files: &mut Files) -> Result<()> {
        if self.browser.is_none() {
            let app = self.app.as_ref().ok_or_else(CommandError::storage)?;
            let server = crate::browser::Service::start(app.clone())?;
            files.set_browser_origin(Some(server.origin.clone()));
            self.browser = Some(server);
        }
        Ok(())
    }
    pub fn open_browser(&self) -> Result<()> {
        let url = self
            .browser
            .as_ref()
            .map(|server| server.launch_url())
            .ok_or_else(|| CommandError::new(503, "浏览器服务尚未启动。"))?;
        let path = self.load()?.browser_path;
        if path.is_empty() || !Path::new(&path).is_file() {
            return windows::open(&url);
        }
        use std::os::windows::process::CommandExt;
        if Command::new(path)
            .arg(&url)
            .creation_flags(0x08000000)
            .spawn()
            .is_err()
        {
            windows::open(&url)?;
        }
        Ok(())
    }
}
pub fn browsers() -> Vec<Value> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut result = vec![json!({"name":"系统默认浏览器","path":""})];
    let mut seen = std::collections::HashSet::new();
    for (name, exe, relative) in [
        (
            "Microsoft Edge",
            "msedge.exe",
            "Microsoft/Edge/Application/msedge.exe",
        ),
        (
            "Google Chrome",
            "chrome.exe",
            "Google/Chrome/Application/chrome.exe",
        ),
        (
            "Mozilla Firefox",
            "firefox.exe",
            "Mozilla Firefox/firefox.exe",
        ),
        (
            "Brave",
            "brave.exe",
            "BraveSoftware/Brave-Browser/Application/brave.exe",
        ),
    ] {
        let key = format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe}");
        let mut paths = Vec::new();
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            if let Ok(Some(path)) = registry_read(&key, "", hive) {
                paths.push(PathBuf::from(path.trim_matches('"')));
            }
        }
        for variable in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(variable) {
                paths.push(PathBuf::from(base).join(relative));
            }
        }
        if let Some(path) = paths.into_iter().find(|path| path.is_file()) {
            if seen.insert(path.to_string_lossy().to_lowercase()) {
                result.push(json!({"name":name,"path":path}));
            }
        }
    }
    result
}
pub fn request(
    state: &mut RuntimeData,
    url: &tauri::Url,
    method: &str,
    body: &Value,
    revision: Option<i64>,
) -> Result<Value> {
    match (method, url.path()) {
        ("GET", "/api/desktop/settings") => state.settings.read(),
        ("PUT", "/api/desktop/settings") => state.settings.update(body, revision, &mut state.files),
        ("GET", "/api/desktop/browsers") => Ok(json!(browsers())),
        ("POST", "/api/desktop/browsers/pick") => {
            let selected = rfd::FileDialog::new()
                .set_title("选择浏览器程序")
                .add_filter("浏览器程序", &["exe"])
                .pick_file();
            if let Some(path) = &selected {
                state.settings.selected_browsers.insert(path.clone());
            }
            Ok(selected.map_or(
                Value::Null,
                |path| json!({"name":path.file_stem().map(|v|v.to_string_lossy()),"path":path}),
            ))
        }
        ("POST", "/api/desktop/browser/open") => {
            if !state.settings.load()?.browser_enabled {
                return Err(CommandError::new(409, "请先开启浏览器访问。"));
            }
            state.settings.start_service(&mut state.files)?;
            state.settings.open_browser()?;
            Ok(Value::Null)
        }
        _ => Err(CommandError::new(404, "不支持此桌面操作。")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StartupCleanup(String);
    impl Drop for StartupCleanup {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Registry::{REG_BINARY, REG_SZ};
            let _ = registry_write(STARTUP_RUN_KEY, &self.0, REG_SZ, None);
            let _ = registry_write(STARTUP_APPROVAL_KEY, &self.0, REG_BINARY, None);
        }
    }

    #[test]
    fn startup_approval_readback_reenable_and_failed_save_rollback() {
        use windows_sys::Win32::System::Registry::REG_BINARY;
        let home = std::env::temp_dir().join(format!("startup-approval-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        let source = home.to_string_lossy();
        let settings_path = home.join("desktop-settings.json");
        let _source = Variable::set("DBA_NATIVE_SOURCE_ROOT", Some(&source));
        let _path = Variable::set(
            "DBA_TAURI_DESKTOP_SETTINGS",
            Some(&settings_path.to_string_lossy()),
        );
        let mut settings = Settings::new(&home);
        let (name, command) = settings.startup().unwrap();
        let _cleanup = StartupCleanup(name.clone());
        let mut files = Files::new(&home).unwrap();
        assert_eq!(settings.read().unwrap()["auto_start"], false);
        settings.register(Some(&command), None).unwrap();
        assert_eq!(settings.read().unwrap()["auto_start"], true);
        for (flag, enabled) in [(2, true), (3, false), (6, true), (7, false)] {
            let before = settings.read().unwrap();
            let mut marker = vec![flag, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            if !enabled {
                marker[4] = 42;
            }
            registry_write(STARTUP_APPROVAL_KEY, &name, REG_BINARY, Some(&marker)).unwrap();
            let state = settings.read().unwrap();
            assert_eq!(state["auto_start"], enabled);
            assert_eq!(state["startup_conflict"], false);
            assert_ne!(before["revision"], state["revision"]);
            assert!(settings
                .update(
                    &json!({"auto_start":true}),
                    before["revision"].as_i64(),
                    &mut files
                )
                .is_err());
            let preserved = settings
                .update(
                    &json!({"silent_start":true}),
                    state["revision"].as_i64(),
                    &mut files,
                )
                .unwrap();
            assert_eq!(preserved["auto_start"], enabled);
            assert_eq!(
                settings.approval().unwrap().as_deref(),
                Some(marker.as_slice())
            );
            let restored = settings
                .update(
                    &json!({"auto_start":true}),
                    preserved["revision"].as_i64(),
                    &mut files,
                )
                .unwrap();
            assert_eq!(restored["auto_start"], true);
            assert_eq!(
                settings.approval().unwrap().as_deref(),
                Some(STARTUP_APPROVAL_ENABLED.as_slice())
            );
        }
        let marker = [3, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0];
        registry_write(STARTUP_APPROVAL_KEY, &name, REG_BINARY, Some(&marker)).unwrap();
        let permissions = fs::metadata(&settings.path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&settings.path, read_only).unwrap();
        let before = settings.read().unwrap();
        assert!(settings
            .update(
                &json!({"auto_start":true}),
                before["revision"].as_i64(),
                &mut files
            )
            .is_err());
        assert_eq!(
            settings.registration().unwrap().as_deref(),
            Some(command.as_str())
        );
        assert_eq!(
            settings.approval().unwrap().as_deref(),
            Some(marker.as_slice())
        );
        fs::set_permissions(&settings.path, permissions).unwrap();
        let before = settings.read().unwrap();
        let disabled = settings
            .update(
                &json!({"auto_start":false}),
                before["revision"].as_i64(),
                &mut files,
            )
            .unwrap();
        assert_eq!(disabled["auto_start"], false);
        assert!(
            settings.registration().unwrap().is_none() && settings.approval().unwrap().is_none()
        );
    }

    struct Variable {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }
    impl Variable {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let previous = std::env::var_os(key);
            if let Some(value) = value {
                std::env::set_var(key, value)
            } else {
                std::env::remove_var(key)
            }
            Self { key, previous }
        }
    }
    impl Drop for Variable {
        fn drop(&mut self) {
            if let Some(value) = &self.previous {
                std::env::set_var(self.key, value)
            } else {
                std::env::remove_var(self.key)
            }
        }
    }
}
