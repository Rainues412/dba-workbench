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
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tauri::Emitter;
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
    pub browser: Option<windows::Process>,
    pub browser_url: Option<String>,
    pub active_browser: bool,
    pub last_error: Option<String>,
    root: PathBuf,
    source_root: Option<PathBuf>,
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
    let value: Vec<u16> = bytes.chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0).collect();
    Ok(Some(String::from_utf16_lossy(&value)))
}
fn registry_write(key: &str, name: &str, kind: u32, value: Option<&[u8]>) -> Result<()> {
    use windows_sys::Win32::System::Registry::*;
    let mut handle = std::ptr::null_mut();
    let status = unsafe {
        if value.is_some() {
            RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, std::ptr::null(), 0,
                KEY_SET_VALUE, std::ptr::null(), &mut handle, std::ptr::null_mut())
        } else {
            RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, KEY_SET_VALUE, &mut handle)
        }
    };
    if status == 2 && value.is_none() { return Ok(()); }
    if status != 0 { return Err(CommandError::new(503, "无法保存 Windows 启动设置。")); }
    let status = unsafe {
        if let Some(bytes) = value {
            RegSetValueExW(handle, wide(name).as_ptr(), 0, kind, bytes.as_ptr(), bytes.len() as u32)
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
            browser_url: None,
            active_browser: false,
            last_error: None,
            root: root.into(),
            source_root: std::env::var_os("DBA_NATIVE_SOURCE_ROOT").map(PathBuf::from),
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
        registry_read(
            STARTUP_RUN_KEY,
            &self.startup()?.0,
            HKEY_CURRENT_USER,
        )
    }
    fn approval(&self) -> Result<Option<Vec<u8>>> {
        use windows_sys::Win32::System::Registry::*;
        let Some((kind, value)) = registry_value(STARTUP_APPROVAL_KEY, &self.startup()?.0, HKEY_CURRENT_USER)? else {
            return Ok(None);
        };
        if kind != REG_BINARY || value.len() != 12 {
            return Err(CommandError::new(503, "Windows 自启状态格式不正确，请在启动应用中核对。"));
        }
        Ok(Some(value))
    }
    fn register(&self, value: Option<&str>, approval: Option<&[u8]>) -> Result<()> {
        use windows_sys::Win32::System::Registry::*;
        let name = self.startup()?.0;
        let bytes = value.map(|text| wide(text).into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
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
                serde_json::to_vec(&json!([result, registration, command, approval])).map_err(io_error)?,
            )[..12],
            16,
        )
        .map_err(io_error)?
            + 1;
        result["auto_start"] = json!(registration.as_deref() == Some(&command) && !startup_disabled(approval.as_deref()));
        result["startup_conflict"] = json!(registration
            .as_deref()
            .is_some_and(|value| value != command));
        result["native_window"] = json!(!self.active_browser);
        result["revision"] = json!(revision);
        result["browser_running"] = json!(self.browser_url.is_some());
        result["browser_url"] = json!(self
            .browser_url
            .as_ref()
            .map(|url| url.split('#').next().unwrap_or(url)));
        result["browser_component_ready"] = json!(self.component_python().is_some());
        result["browser_component_removable"] =
            json!(self.source_python().is_none() && self.component_root().is_dir());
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
            return Err(CommandError::new(428, "If-Match is required"));
        }
        if before["revision"].as_i64() != revision {
            return Err(CommandError::new(409, "设置已发生变化，请重新读取后再试。"));
        }
        let values = changes
            .as_object()
            .ok_or_else(|| crypto::error("Invalid settings"))?;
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
                self.ensure_component()?;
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
            if let Err(error) = self.register(enabled.then_some(command.as_str()), enabled.then_some(STARTUP_APPROVAL_ENABLED.as_slice()))
            {
                let restored = self.register(old.as_deref(), old_approval.as_deref());
                let _ = fs::remove_file(&temporary);
                if restored.is_err() { return Err(CommandError::new(503, "自启设置保存及恢复失败，请在 Windows 启动应用中核对。")); }
                return Err(error);
            }
        }
        if fs::rename(&temporary, &self.path).is_err() {
            if values.contains_key("auto_start") && self.register(old.as_deref(), old_approval.as_deref()).is_err() {
                let _ = fs::remove_file(&temporary);
                return Err(CommandError::new(503, "设置保存失败，原自启状态未能恢复，请在 Windows 启动应用中核对。"));
            }
            let _ = fs::remove_file(&temporary);
            return Err(CommandError::new(503, "设置保存失败，请检查本机权限。"));
        }
        self.last_error = None;
        self.read()
    }
    fn version(&self) -> String {
        let version = std::env::var("DBA_BROWSER_COMPONENT_VERSION")
            .unwrap_or_else(|_| env!("DBA_APP_VERSION").into());
        if version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        {
            version
        } else {
            "invalid".into()
        }
    }
    fn component_root(&self) -> PathBuf {
        self.root
            .join("components/browser-service")
            .join(self.version())
    }
    fn source_python(&self) -> Option<(PathBuf, PathBuf)> {
        let source = self.source_root.as_ref()?;
        let python = source.join(".runtime/.venv/Scripts/pythonw.exe");
        (python.is_file() && source.join("server/browser_service.py").is_file())
            .then_some((python, source.clone()))
    }
    fn component_python(&self) -> Option<PathBuf> {
        if let Some((python, _)) = self.source_python() {
            return Some(python);
        }
        let root = self.component_root();
        let path = root.join("python/pythonw.exe");
        let manifest = fs::read(root.join("component.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())?;
        (path.is_file()
            && root.join("server/browser_service.py").is_file()
            && manifest["version"] == self.version())
        .then_some(path)
    }
    fn progress(&self, phase: &str, received: u64, total: Option<u64>) {
        if let Some(app) = &self.app {
            let _ = app.emit(
                "browser-component-progress",
                json!({"phase":phase,"received":received,"total":total}),
            );
        }
    }
    pub fn ensure_component(&mut self) -> Result<()> {
        if self.component_python().is_some() {
            return Ok(());
        }
        let version = self.version();
        if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return Err(crypto::error("Invalid browser component version"));
        }
        self.progress("downloading", 0, None);
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(900))
            .user_agent("DBA-Workbench")
            .build()
            .map_err(io_error)?;
        let name = format!("DBA-Workbench-Browser-Service-{version}-windows-x64.zip");
        let base = std::env::var("DBA_BROWSER_COMPONENT_BASE_URL").unwrap_or_else(|_| {
            format!("https://github.com/Rainues412/dba-workbench/releases/download/v{version}")
        });
        let base_url = tauri::Url::parse(&base).map_err(io_error)?;
        if base_url.scheme() != "https"
            && !(cfg!(debug_assertions)
                && base_url.scheme() == "http"
                && matches!(base_url.host_str(), Some("127.0.0.1" | "localhost")))
        {
            return Err(crypto::error("组件下载必须使用 HTTPS。"));
        }
        let checksum = client
            .get(format!("{base}/{name}.sha256"))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|error| {
                CommandError::new(
                    503,
                    if error.status() == Some(reqwest::StatusCode::NOT_FOUND) {
                        "当前版本尚未提供浏览器组件。"
                    } else {
                        "组件下载失败，请检查网络后重试。"
                    },
                )
            })?
            .text()
            .map_err(io_error)?;
        let hash = checksum
            .split_whitespace()
            .next()
            .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| CommandError::new(503, "组件校验信息无效。"))?;
        let root = self.component_root();
        let parent = root.parent().unwrap();
        crate::native_backups::safe_dir(parent)?;
        fs::create_dir_all(parent).map_err(io_error)?;
        let archive = parent.join(format!("download-{}.zip", uuid::Uuid::new_v4()));
        let staging = parent.join(format!("install-{}", uuid::Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut response = client
                .get(format!("{base}/{name}"))
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(io_error)?;
            let total = response.content_length();
            if total.is_some_and(|size| size > 512 * 1024 * 1024) {
                return Err(crypto::error("服务组件超过允许大小。"));
            }
            let mut output = fs::File::create(&archive).map_err(io_error)?;
            let mut received = 0u64;
            let mut bytes = [0u8; 65536];
            loop {
                let count = response.read(&mut bytes).map_err(io_error)?;
                if count == 0 {
                    break;
                }
                received += count as u64;
                if received > 512 * 1024 * 1024 {
                    return Err(crypto::error("服务组件超过允许大小。"));
                }
                output.write_all(&bytes[..count]).map_err(io_error)?;
                self.progress("downloading", received, total);
            }
            output.sync_all().map_err(io_error)?;
            drop(output);
            self.progress("verifying", received, total);
            use sha2::{Digest, Sha256};
            let mut input = fs::File::open(&archive).map_err(io_error)?;
            let mut digest = Sha256::new();
            loop {
                let count = input.read(&mut bytes).map_err(io_error)?;
                if count == 0 {
                    break;
                }
                digest.update(&bytes[..count]);
            }
            if hex::encode(digest.finalize()) != hash.to_lowercase() {
                return Err(CommandError::new(503, "组件校验失败，未启用浏览器访问。"));
            }
            self.progress("installing", received, total);
            fs::create_dir(&staging).map_err(io_error)?;
            let mut zip = zip::ZipArchive::new(fs::File::open(&archive).map_err(io_error)?)
                .map_err(io_error)?;
            let mut expanded = 0u64;
            if zip.len() > 30000 {
                return Err(crypto::error("组件文件过多。"));
            }
            for index in 0..zip.len() {
                let mut entry = zip.by_index(index).map_err(io_error)?;
                let name = entry
                    .enclosed_name()
                    .ok_or_else(|| crypto::error("组件包含无效路径。"))?;
                if entry
                    .unix_mode()
                    .is_some_and(|mode| mode & 0o170000 == 0o120000)
                {
                    return Err(crypto::error("组件不能包含符号链接。"));
                }
                expanded = expanded
                    .checked_add(entry.size())
                    .ok_or_else(|| crypto::error("组件过大。"))?;
                if expanded > 1536 * 1024 * 1024 {
                    return Err(crypto::error("组件展开大小超过限制。"));
                }
                let path = staging.join(name);
                if entry.is_dir() {
                    fs::create_dir_all(path).map_err(io_error)?;
                    continue;
                }
                fs::create_dir_all(path.parent().unwrap()).map_err(io_error)?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map_err(io_error)?;
                std::io::copy(&mut entry, &mut file).map_err(io_error)?;
            }
            let manifest: Value = serde_json::from_slice(
                &fs::read(staging.join("component.json")).map_err(io_error)?,
            )
            .map_err(io_error)?;
            if manifest["version"] != version
                || manifest["format"] != "dba-browser-service-v1"
                || !staging.join("python/pythonw.exe").is_file()
                || !staging.join("server/browser_service.py").is_file()
            {
                return Err(crypto::error("组件内容或版本不匹配。"));
            }
            if root.exists() {
                return Err(CommandError::new(
                    409,
                    "已有服务组件目录，请先移除不完整组件。",
                ));
            }
            fs::rename(&staging, &root).map_err(io_error)?;
            self.progress("ready", received, total);
            Ok(())
        })();
        let _ = fs::remove_file(&archive);
        if staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        if result.is_err() {
            self.progress("failed", 0, None);
        }
        result
    }
    pub fn start_service(&mut self, files: &mut Files) -> Result<()> {
        if self
            .browser
            .as_mut()
            .is_some_and(|process| process.child.try_wait().ok().flatten().is_none())
        {
            return Ok(());
        }
        self.browser_url = None;
        let python = self
            .component_python()
            .ok_or_else(|| CommandError::new(503, "浏览器服务组件未安装。"))?;
        let source = self
            .source_python()
            .map(|(_, source)| source)
            .unwrap_or_else(|| self.component_root());
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(io_error)?;
        let port = listener.local_addr().map_err(io_error)?.port();
        drop(listener);
        let token = crypto::encoded(&crypto::random(32));
        let origin = format!("http://127.0.0.1:{port}");
        // The native host owns the preview engine; both modes use the same instance.
        let _ = files.ensure_viewer();
        let log_dir = self.root.join("logs");
        fs::create_dir_all(&log_dir).map_err(io_error)?;
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir.join("browser-service.log"))
            .map_err(io_error)?;
        let mut command = Command::new(python);
        command
            .arg("-B")
            .arg(source.join("server/browser_service.py"))
            .env("DBA_DATA_DIR", &self.root)
            .env("DBA_PORT", port.to_string())
            .env("DBA_MODE", "local")
            .env("DBA_OPEN_BROWSER", "false")
            .env("DBA_BROWSER_LAUNCH_TOKEN", &token)
            .env("DBA_DESKTOP_SETTINGS_FILE", &self.path)
            .env(
                "DBA_BROWSER_COMPONENT_NATIVE_HOST",
                std::env::current_exe().map_err(io_error)?,
            )
            .env("DBA_NATIVE_STARTUP_NAME", self.startup()?.0)
            .env(
                "DBA_FILE_VIEWER_URL",
                files.viewer_url().unwrap_or("http://127.0.0.1:8012"),
            )
            .env("DBA_FILE_VIEWER_KEY", files.viewer_key())
            .env("DBA_LOCAL_CAPABILITIES_FILE", files.capability_path())
            .env("DBA_FOLDER_ENROLLMENT", "true")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("TEMP", self.root.join("temp"))
            .env("TMP", self.root.join("temp"))
            .current_dir(&source)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(io_error)?)
            .stderr(log);
        fs::create_dir_all(self.root.join("temp")).map_err(io_error)?;
        let mut process = windows::Process::spawn(&mut command)?;
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(1))
            .build()
            .map_err(io_error)?;
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if process.child.try_wait().map_err(io_error)?.is_some() {
                return Err(CommandError::new(
                    503,
                    "浏览器服务启动失败，请查看运行日志。",
                ));
            }
            if client
                .get(format!("{origin}/api/auth/status"))
                .send()
                .is_ok_and(|response| response.status().is_success())
            {
                self.browser = Some(process);
                self.browser_url = Some(format!("{origin}/#desktop={token}"));
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(CommandError::new(
            503,
            "浏览器服务启动超时，已保留 Tauri 启动方式。",
        ))
    }
    pub fn open_browser(&self) -> Result<()> {
        let url = self
            .browser_url
            .as_ref()
            .ok_or_else(|| CommandError::new(503, "浏览器服务尚未启动。"))?;
        let path = self.load()?.browser_path;
        if path.is_empty() || !Path::new(&path).is_file() {
            return windows::open(url);
        }
        use std::os::windows::process::CommandExt;
        if Command::new(path)
            .arg(url)
            .creation_flags(0x08000000)
            .spawn()
            .is_err()
        {
            windows::open(url)?;
        }
        Ok(())
    }
    pub fn remove_component(&mut self) -> Result<()> {
        if self.source_python().is_some() {
            return Err(CommandError::new(409, "当前使用源码环境，无需移除组件。"));
        }
        if self.load()?.browser_enabled || self.browser.is_some() {
            return Err(CommandError::new(
                409,
                "请关闭浏览器访问并重新启动工作台后再移除组件。",
            ));
        }
        let root = self.component_root();
        crate::native_backups::safe_dir(&root)?;
        if root.exists() {
            fs::remove_dir_all(root).map_err(io_error)?;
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
            state.settings.ensure_component()?;
            state.settings.start_service(&mut state.files)?;
            state.settings.open_browser()?;
            Ok(Value::Null)
        }
        ("DELETE", "/api/desktop/browser-component") => {
            state.settings.remove_component()?;
            state.settings.read()
        }
        _ => Err(CommandError::new(404, "Unknown desktop endpoint")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    };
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
        let _path = Variable::set("DBA_TAURI_DESKTOP_SETTINGS", Some(&settings_path.to_string_lossy()));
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
            if !enabled { marker[4] = 42; }
            registry_write(STARTUP_APPROVAL_KEY, &name, REG_BINARY, Some(&marker)).unwrap();
            let state = settings.read().unwrap();
            assert_eq!(state["auto_start"], enabled);
            assert_eq!(state["startup_conflict"], false);
            assert_ne!(before["revision"], state["revision"]);
            assert!(settings.update(&json!({"auto_start":true}), before["revision"].as_i64(), &mut files).is_err());
            let preserved = settings.update(&json!({"silent_start":true}), state["revision"].as_i64(), &mut files).unwrap();
            assert_eq!(preserved["auto_start"], enabled);
            assert_eq!(settings.approval().unwrap().as_deref(), Some(marker.as_slice()));
            let restored = settings.update(&json!({"auto_start":true}), preserved["revision"].as_i64(), &mut files).unwrap();
            assert_eq!(restored["auto_start"], true);
            assert_eq!(settings.approval().unwrap().as_deref(), Some(STARTUP_APPROVAL_ENABLED.as_slice()));
        }
        let marker = [3, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0];
        registry_write(STARTUP_APPROVAL_KEY, &name, REG_BINARY, Some(&marker)).unwrap();
        let permissions = fs::metadata(&settings.path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&settings.path, read_only).unwrap();
        let before = settings.read().unwrap();
        assert!(settings.update(&json!({"auto_start":true}), before["revision"].as_i64(), &mut files).is_err());
        assert_eq!(settings.registration().unwrap().as_deref(), Some(command.as_str()));
        assert_eq!(settings.approval().unwrap().as_deref(), Some(marker.as_slice()));
        fs::set_permissions(&settings.path, permissions).unwrap();
        let before = settings.read().unwrap();
        let disabled = settings.update(&json!({"auto_start":false}), before["revision"].as_i64(), &mut files).unwrap();
        assert_eq!(disabled["auto_start"], false);
        assert!(settings.registration().unwrap().is_none() && settings.approval().unwrap().is_none());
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
    struct Server {
        url: String,
        stop: Arc<AtomicBool>,
        corrupt: Arc<AtomicBool>,
        archive: Arc<Mutex<Vec<u8>>>,
    }
    impl Server {
        fn new(archive: Vec<u8>) -> Self {
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let url = format!("http://{}", server.server_addr());
            let stop = Arc::new(AtomicBool::new(false));
            let corrupt = Arc::new(AtomicBool::new(false));
            let archive = Arc::new(Mutex::new(archive));
            let (stopping, bad, data) = (stop.clone(), corrupt.clone(), archive.clone());
            std::thread::spawn(move || {
                while !stopping.load(Ordering::Relaxed) {
                    if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(100)) {
                        let bytes = data.lock().unwrap().clone();
                        let response = if request.url().ends_with(".sha256") {
                            tiny_http::Response::from_data(if bad.load(Ordering::Relaxed) {
                                format!("{} *component.zip", "0".repeat(64)).into_bytes()
                            } else {
                                format!("{} *component.zip", crypto::digest(&bytes)).into_bytes()
                            })
                        } else {
                            tiny_http::Response::from_data(bytes)
                        };
                        let _ = request.respond(response);
                    }
                }
            });
            Self {
                url,
                stop,
                corrupt,
                archive,
            }
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed)
        }
    }

    #[test]
    fn component_verification_install_and_real_service_lifecycle() {
        let Some(archive) = std::env::var_os("DBA_BROWSER_TEST_COMPONENT") else {
            return;
        };
        let server = Server::new(fs::read(archive).unwrap());
        let _url = Variable::set("DBA_BROWSER_COMPONENT_BASE_URL", Some(&server.url));
        let _version = Variable::set("DBA_BROWSER_COMPONENT_VERSION", Some("0.0.0"));
        let _source = Variable::set("DBA_NATIVE_SOURCE_ROOT", None);
        let _proxy = Variable::set("NO_PROXY", Some("127.0.0.1,localhost"));
        let home =
            std::env::temp_dir().join(format!("component-lifecycle-{}", uuid::Uuid::new_v4()));
        let root = home.join("data");
        fs::create_dir_all(&root).unwrap();
        let db = root.join("workspace.db");
        crate::migrations::migrate(&db).unwrap();
        crate::native_runtime::create_session(&db).unwrap();
        let mut state = RuntimeData::new(db.clone()).unwrap();
        server.corrupt.store(true, Ordering::Relaxed);
        let before = state.settings.read().unwrap();
        let revision = before["revision"].as_i64();
        assert!(state
            .settings
            .update(&json!({"browser_enabled":true}), revision, &mut state.files)
            .is_err());
        assert!(!state.settings.load().unwrap().browser_enabled);
        assert!(!state.settings.component_root().exists());
        server.corrupt.store(false, Ordering::Relaxed);
        state
            .settings
            .update(&json!({"browser_enabled":true}), revision, &mut state.files)
            .unwrap();
        assert!(state.settings.load().unwrap().browser_enabled);
        assert!(state.settings.component_python().is_some());
        let launch = tauri::Url::parse(state.settings.browser_url.as_ref().unwrap()).unwrap();
        let token = launch.fragment().unwrap().strip_prefix("desktop=").unwrap();
        let origin = format!("http://127.0.0.1:{}", launch.port().unwrap());
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let logged = client
            .post(format!("{origin}/api/auth/desktop"))
            .header("X-DBA-Desktop-Token", token)
            .send()
            .unwrap();
        assert_eq!(logged.status(), 204);
        let cookie = logged
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let session: Value = client
            .get(format!("{origin}/api/auth/status"))
            .header("Cookie", &cookie)
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(session["authenticated"], true);
        let remote: Value = client
            .get(format!("{origin}/api/desktop/settings"))
            .header("Cookie", &cookie)
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(remote["browser_enabled"], true);
        assert_eq!(
            remote["startup_conflict"],
            state.settings.read().unwrap()["startup_conflict"]
        );
        let response = client
            .put(format!("{origin}/api/desktop/settings"))
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", session["csrf_token"].as_str().unwrap())
            .header("If-Match", remote["revision"].to_string())
            .json(&json!({"browser_enabled":false}))
            .send()
            .unwrap();
        assert_eq!(response.status(), 200);
        assert!(!state.settings.load().unwrap().browser_enabled);
        assert!(state.settings.remove_component().is_err());
        state.settings.browser = None;
        state.settings.browser_url = None;
        state.settings.remove_component().unwrap();
        assert!(!state.settings.component_root().exists());
        assert!(db.is_file());
        assert!(client
            .get(format!("{origin}/api/auth/status"))
            .send()
            .is_err());
        // Removal must not make a valid component impossible to install again.
        state.settings.ensure_component().unwrap();
        assert!(state.settings.component_python().is_some());
        assert_eq!(
            state.settings.read().unwrap()["browser_component_removable"],
            true
        );
        state.settings.remove_component().unwrap();
        assert!(!state.settings.component_root().exists());
        assert!(db.is_file());
        // A ZIP-slip payload with a correct download hash still cannot be installed.
        let mut output = std::io::Cursor::new(Vec::new());
        {
            let mut archive = zip::ZipWriter::new(&mut output);
            archive
                .start_file("../escape.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(b"test-only").unwrap();
            archive.finish().unwrap();
        }
        *server.archive.lock().unwrap() = output.into_inner();
        assert!(state.settings.ensure_component().is_err());
        assert!(!root.join("escape.exe").exists());
        drop(state);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn source_browser_enable_and_reopen_release_database_lock() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let python = source.join(".runtime/.venv/Scripts/pythonw.exe");
        if !python.is_file() {
            return;
        }
        let home = std::env::temp_dir().join(format!("source-browser-lock-{}", uuid::Uuid::new_v4()));
        let db = home.join("data/workspace.db");
        crate::migrations::migrate(&db).unwrap();
        let token = crate::native_runtime::create_session(&db).unwrap();
        let csrf = "source-browser-test-csrf";
        let mut conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute("UPDATE sessions SET csrf_hash=?1 WHERE token_hash=?2", rusqlite::params![crypto::digest(csrf), crypto::digest(&token)]).unwrap();
        let mut state = RuntimeData::new(db.clone()).unwrap();
        state.settings.source_root = Some(source.into());
        // The test executable treats the URL as an unmatched test filter.
        let browser_probe = std::env::current_exe().unwrap();
        state.settings.selected_browsers.insert(browser_probe.clone());
        let before = state.settings.read().unwrap();
        let changes = json!({"browser_enabled":true,"browser_path":browser_probe});
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        assert!(state.settings.update(&changes, before["revision"].as_i64(), &mut state.files).is_err());
        assert!(!state.settings.load().unwrap().browser_enabled);
        assert!(fs::read_to_string(home.join("data/logs/browser-service.log")).unwrap().contains("database is locked"));
        tx.rollback().unwrap();

        let settings_url = tauri::Url::parse("http://native.local/api/desktop/settings").unwrap();
        let enabled = crate::desktop_db::external_change(&db, Some(&token), csrf, |_| {
            request(&mut state, &settings_url, "PUT", &changes, before["revision"].as_i64())
        }).unwrap();
        assert_eq!(enabled["browser_enabled"], true);
        let client = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();
        let launch = tauri::Url::parse(state.settings.browser_url.as_ref().unwrap()).unwrap();
        let origin = launch.origin().ascii_serialization();
        assert!(client.get(format!("{origin}/")).send().unwrap().status().is_success());
        let login = client.post(format!("{origin}/api/auth/desktop"))
            .header("X-DBA-Desktop-Token", launch.fragment().unwrap().strip_prefix("desktop=").unwrap())
            .send().unwrap();
        assert_eq!(login.status(), 204);

        // "Open now" must also restart an exited service outside the writer transaction.
        state.settings.browser = None;
        state.settings.browser_url = None;
        let open_url = tauri::Url::parse("http://native.local/api/desktop/browser/open").unwrap();
        crate::desktop_db::external_change(&db, Some(&token), csrf, |_| {
            request(&mut state, &open_url, "POST", &Value::Null, None)
        }).unwrap();
        assert!(state.settings.browser_url.is_some());
        let revision = state.settings.read().unwrap()["revision"].as_i64();
        crate::desktop_db::external_change(&db, Some(&token), csrf, |_| {
            request(&mut state, &settings_url, "PUT", &json!({"browser_enabled":false}), revision)
        }).unwrap();
        assert!(!state.settings.load().unwrap().browser_enabled);
        drop(state);
        drop(conn);
        // Keep the isolated regression database and service log as verification evidence.
    }

    #[test]
    fn source_environment_is_reusable_but_never_removed() {
        let home = std::env::temp_dir().join(format!("source-component-{}", uuid::Uuid::new_v4()));
        let source = home.join("source");
        let python = source.join(".runtime/.venv/Scripts/pythonw.exe");
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::create_dir_all(source.join("server")).unwrap();
        fs::write(&python, b"test-only").unwrap();
        fs::write(source.join("server/browser_service.py"), b"test-only").unwrap();
        let mut settings = Settings::new(&home.join("data"));
        settings.source_root = Some(source.clone());
        assert_eq!(settings.read().unwrap()["browser_component_ready"], true);
        assert_eq!(
            settings.read().unwrap()["browser_component_removable"],
            false
        );
        settings.ensure_component().unwrap();
        assert!(settings.remove_component().is_err());
        assert!(python.is_file());
        assert!(source.join("server/browser_service.py").is_file());
        assert!(!settings.component_root().exists());
        fs::remove_dir_all(home).unwrap();
    }
}
