use crate::{
    desktop_db::{query_rows, CommandError, Result},
    native_backups as backups, native_crypto as crypto,
    native_runtime::RuntimeData,
    native_windows as windows,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
pub struct Files {
    pub root: PathBuf,
    capability_file: PathBuf,
    grants: Arc<Mutex<HashMap<String, (PathBuf, Instant)>>>,
    origin: String,
    browser_origin: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    pub viewer: Option<windows::Process>,
    viewer_origin: Option<String>,
    viewer_key: String,
}
fn plain(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches("\\\\?\\")
        .replace('/', "\\")
        .to_lowercase()
}
fn disk_path(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().trim_start_matches("\\\\?\\"))
}
fn io_error(_: impl std::fmt::Display) -> CommandError {
    CommandError::storage()
}
fn query(url: &tauri::Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}
impl Files {
    pub fn new(root: &Path) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(io_error)?;
        let address = listener.local_addr().map_err(io_error)?;
        let server = tiny_http::Server::from_listener(listener, None).map_err(io_error)?;
        let grants: Arc<Mutex<HashMap<String, (PathBuf, Instant)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let browser_origin = Arc::new(Mutex::new(None::<String>));
        let allowed_origin = browser_origin.clone();
        let serving = grants.clone();
        let stopping = stop.clone();
        std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(200)) {
                    let origin = allowed_origin.lock().ok().and_then(|v| v.clone());
                    let response = serve_file(&request, &serving, origin.as_deref());
                    let _ = request.respond(response);
                }
            }
        });
        let capability_file = std::env::var_os("DBA_LOCAL_CAPABILITIES_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                root.parent()
                    .unwrap_or(root)
                    .join("local-capabilities.json")
            });
        Ok(Self {
            root: root.into(),
            capability_file,
            grants,
            origin: format!("http://{address}"),
            browser_origin,
            stop,
            viewer: None,
            viewer_origin: None,
            viewer_key: crypto::encoded(&crypto::random(32)),
        })
    }
    fn capabilities(&self) -> Result<Value> {
        match fs::read(&self.capability_file) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| crypto::error("目录授权配置损坏。"))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(
                json!({"allowed_roots":[],"allowed_actions":["open","folder","edit","pick-folder","scan"]}),
            ),
            Err(error) => Err(io_error(error)),
        }
    }
    fn require(&self, action: &str) -> Result<()> {
        let config = self.capabilities()?;
        if !config["allowed_actions"]
            .as_array()
            .is_some_and(|values| values.iter().any(|value| value == action))
        {
            return Err(CommandError::new(403, "本机动作未获允许。"));
        }
        Ok(())
    }
    pub fn resolve(&self, raw: &str, directory: bool) -> Result<PathBuf> {
        let raw = raw.trim().trim_matches('"');
        if raw.starts_with("\\\\") || raw.starts_with("//") || !Path::new(raw).is_absolute() {
            return Err(CommandError::new(403, "路径必须是本机绝对路径。"));
        }
        let path = disk_path(
            &fs::canonicalize(raw).map_err(|_| CommandError::new(404, "路径不存在或无法解析。"))?,
        );
        let config = self.capabilities()?;
        let mut roots = config["allowed_roots"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(allowed) = std::env::var_os("DBA_ALLOWED_ROOTS") {
            roots.extend(std::env::split_paths(&allowed).map(|path| json!(path)));
        }
        let accepted = roots
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|root| fs::canonicalize(root).ok())
            .any(|root| {
                let root = plain(&root);
                let target = plain(&path);
                target == root || target.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
            });
        if !accepted {
            return Err(CommandError::new(403, "路径超出允许目录。"));
        }
        if directory != path.is_dir() || (!directory && !path.is_file()) {
            return Err(crypto::error(if directory {
                "路径不是目录。"
            } else {
                "路径不是文件。"
            }));
        }
        Ok(path)
    }
    fn enroll(&self, path: &Path) -> Result<PathBuf> {
        let path = disk_path(&fs::canonicalize(path).map_err(io_error)?);
        if !path.is_dir() || path.parent().is_none() || path.to_string_lossy().starts_with("\\\\") {
            return Err(CommandError::new(
                403,
                "请选择明确的本机目录，不支持整块磁盘或网络路径。",
            ));
        }
        let mut config = self.capabilities()?;
        let mut roots = config["allowed_roots"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !roots
            .iter()
            .filter_map(Value::as_str)
            .any(|root| plain(Path::new(root)) == plain(&path))
        {
            roots.push(json!(path));
        }
        config["allowed_roots"] = json!(roots);
        if let Some(parent) = self.capability_file.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let temporary = self
            .capability_file
            .with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        crypto::write_new(
            &temporary,
            &serde_json::to_vec_pretty(&config).map_err(io_error)?,
        )?;
        fs::rename(temporary, &self.capability_file).map_err(io_error)?;
        Ok(path)
    }
    fn grant(&self, path: PathBuf) -> Result<String> {
        let token = crypto::encoded(&crypto::random(32));
        let mut grants = self.grants.lock().map_err(io_error)?;
        grants.retain(|_, (_, deadline)| *deadline > Instant::now());
        grants.insert(
            token.clone(),
            (path, Instant::now() + Duration::from_secs(1800)),
        );
        Ok(token)
    }
    fn start_viewer(&mut self) -> Result<()> {
        if self
            .viewer
            .as_mut()
            .is_some_and(|process| process.child.try_wait().ok().flatten().is_none())
        {
            return Ok(());
        }
        let executable = std::env::current_exe().map_err(io_error)?;
        let mut roots = Vec::new();
        if let Some(root) = std::env::var_os("DBA_FILE_VIEWER_HOME") {
            roots.push(PathBuf::from(root));
        }
        roots.extend([
            executable.parent().unwrap().join("file-viewer"),
            self.root.join("file-viewer"),
        ]);
        let root = roots
            .into_iter()
            .find(|path| path.join("kkFileView.jar").is_file())
            .ok_or_else(|| {
                CommandError::new(503, "内置文件预览组件不可用，请检查安装是否完整。")
            })?;
        if !root.join(".dba-isolated-office-v1").is_file() {
            return Err(CommandError::new(
                503,
                "文件预览引擎需要更新，请使用新版安装包或重新构建预览引擎。",
            ));
        }
        let reservation = TcpListener::bind(("127.0.0.1", 0)).map_err(io_error)?;
        let port = reservation.local_addr().map_err(io_error)?.port();
        let origin = format!("http://127.0.0.1:{port}");
        let office_reservations = [
            TcpListener::bind(("127.0.0.1", 0)).map_err(io_error)?,
            TcpListener::bind(("127.0.0.1", 0)).map_err(io_error)?,
        ];
        let office_ports = format!(
            "{},{}",
            office_reservations[0]
                .local_addr()
                .map_err(io_error)?
                .port(),
            office_reservations[1]
                .local_addr()
                .map_err(io_error)?
                .port()
        );
        let data = self.root.join("file-viewer");
        let cache = data.join("cache");
        let temporary = data.join("temp");
        let bin = data.join("instance/bin");
        let config = data.join("instance/config");
        for dir in [&cache, &temporary, &bin, &config] {
            backups::safe_dir(dir)?;
            fs::create_dir_all(dir).map_err(io_error)?;
        }
        fs::copy(
            root.join("config/application.properties"),
            config.join("application.properties"),
        )
        .map_err(io_error)?;
        let office = root.join("LibreOfficePortable/App/libreoffice");
        let log_dir = self.root.join("logs");
        fs::create_dir_all(&log_dir).map_err(io_error)?;
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir.join("file-viewer.log"))
            .map_err(io_error)?;
        let mut command = Command::new(root.join("runtime/bin/java.exe"));
        command
            .args([
                "-Dfile.encoding=UTF-8",
                &format!("-Djava.io.tmpdir={}", temporary.display()),
                "-jar",
            ])
            .arg(root.join("kkFileView.jar"))
            .arg(format!("--office.plugin.server.ports={office_ports}"))
            .args([
                "--server.address=127.0.0.1",
                &format!("--server.port={port}"),
                &format!("--base.url={origin}"),
                &format!(
                    "--spring.freemarker.template-loader-path=file:{}/templates/,classpath:/web/",
                    root.to_string_lossy().replace('\\', "/")
                ),
                "--trust.host=127.0.0.1",
                "--not.trust.host=",
                "--local.preview.dir=default",
                &format!("--file.dir={}", cache.to_string_lossy().replace('\\', "/")),
                &format!("--office.home={}", office.display()),
                "--office.preview.type=pdf",
                "--file.upload.disable=true",
                "--delete.password=false",
                "--kk.scriptjs=false",
                "--kk.ignore.ssl=false",
                "--kk.enable.redirect=false",
                "--management.endpoints.web.exposure.include=health",
                "--management.endpoint.health.show-details=never",
                "--logging.level.cn.keking.web.controller.OnlinePreviewController=WARN",
            ])
            .env("KKFILEVIEW_BIN_FOLDER", &bin)
            .env("TEMP", &temporary)
            .env("TMP", &temporary)
            .env("KK_SERVER_PORT", port.to_string())
            .env("KK_BASE_URL", &origin)
            .env("KK_OFFICE_HOME", &office)
            .env("KK_OFFICE_PREVIEW_TYPE", "pdf")
            .env("KK_PDF_SIDEBAR_OPEN", "false")
            .env("KK_FILE_DIR", cache.to_string_lossy().replace('\\', "/"))
            .env("KK_LOCAL_PREVIEW_DIR", "default")
            .env("KK_TRUST_HOST", "127.0.0.1")
            .env("KK_MEDIA_CONVERT_DISABLE", "true")
            .env("KK_DELETE_PASSWORD", "false")
            .env("KK_KEY", &self.viewer_key)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(io_error)?)
            .stderr(log);
        drop(reservation);
        drop(office_reservations);
        self.viewer = Some(windows::Process::spawn(&mut command)?);
        self.viewer_origin = Some(origin);
        Ok(())
    }
    pub fn set_browser_origin(&mut self, origin: Option<String>) {
        *self.browser_origin.lock().unwrap() = origin;
    }
    #[cfg(test)]
    pub fn capability_path(&self) -> &Path {
        &self.capability_file
    }
    fn visual(&mut self, path: PathBuf) -> Result<Value> {
        self.require("open")?;
        let ext = extension(&path);
        let mut source = path.clone();
        let mut converter = "kkFileView";
        if !["md", "markdown"].contains(&ext.as_str()) {
            self.start_viewer()?;
            if ["doc", "docx", "docm", "dot", "dotx", "dotm", "rtf"].contains(&ext.as_str())
                && word_available()
            {
                source = convert_word(&self.root, &path)?;
                converter = "Microsoft Word";
            }
        }
        let token = self.grant(source.clone())?;
        let file_url = format!(
            "{}/preview-file/{token}/{}",
            self.origin,
            source.file_name().unwrap().to_string_lossy()
        );
        let mut source_url = tauri::Url::parse(&file_url).map_err(io_error)?;
        // set_path percent-encodes spaces and non-ASCII filenames consistently.
        source_url.set_path(&format!(
            "/preview-file/{token}/{}",
            source.file_name().unwrap().to_string_lossy()
        ));
        if ["md", "markdown"].contains(&ext.as_str()) {
            return Ok(
                json!({"filename":path.file_name().unwrap().to_string_lossy(),"viewer":"markdown","viewer_url":source_url.as_str(),"asset_url":format!("{}/preview-file/assets/{token}",self.origin)}),
            );
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(2))
            .no_proxy()
            .build()
            .map_err(io_error)?;
        let origin = self.viewer_origin.as_ref().unwrap();
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut ready = false;
        while Instant::now() < deadline {
            if client
                .get(format!("{origin}/actuator/health"))
                .send()
                .is_ok_and(|r| r.status().is_success())
            {
                ready = true;
                break;
            }
            if self
                .viewer
                .as_mut()
                .unwrap()
                .child
                .try_wait()
                .map_err(io_error)?
                .is_some()
            {
                return Err(CommandError::new(503, "文件预览服务启动失败，请检查日志。"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if !ready {
            return Err(CommandError::new(503, "文件预览服务启动超时，请稍后重试。"));
        }
        let mut viewer = tauri::Url::parse(&format!("{origin}/onlinePreview")).map_err(io_error)?;
        viewer
            .query_pairs_mut()
            .append_pair("url", &crypto::standard(source_url.as_str().as_bytes()))
            .append_pair("key", &self.viewer_key);
        Ok(
            json!({"filename":path.file_name().unwrap().to_string_lossy(),"viewer":"kkFileView","viewer_version":"5.0.3","converter":converter,"viewer_url":viewer.as_str()}),
        )
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_lowercase()
}
fn serve_file(
    request: &tiny_http::Request,
    grants: &Arc<Mutex<HashMap<String, (PathBuf, Instant)>>>,
    browser_origin: Option<&str>,
) -> tiny_http::Response<Box<dyn Read + Send>> {
    fn failure(code: u16) -> tiny_http::Response<Box<dyn Read + Send>> {
        tiny_http::Response::from_string("File unavailable")
            .with_status_code(code)
            .boxed()
    }
    if !matches!(
        request.method(),
        tiny_http::Method::Get | tiny_http::Method::Head
    ) {
        return failure(405);
    }
    let Ok(url) = tauri::Url::parse(&format!("http://local{}", request.url())) else {
        return failure(404);
    };
    let segments: Vec<_> = url.path().trim_start_matches('/').split('/').collect();
    if segments.len() < 3 || segments[0] != "preview-file" {
        return failure(404);
    }
    let asset = segments[1] == "assets";
    let token = if asset { segments[2] } else { segments[1] };
    let path = grants.lock().ok().and_then(|grants| {
        grants
            .get(token)
            .filter(|(_, deadline)| *deadline > Instant::now())
            .map(|(path, _)| path.clone())
    });
    let Some(mut path) = path else {
        return failure(403);
    };
    if fs::canonicalize(&path)
        .ok()
        .is_none_or(|actual| plain(&actual) != plain(&path))
    {
        return failure(403);
    }
    if asset {
        if !["md", "markdown"].contains(&extension(&path).as_str()) {
            return failure(403);
        }
        let Some(reference) = query(&url, "path") else {
            return failure(404);
        };
        if reference.contains("://") || Path::new(&reference).is_absolute() {
            return failure(403);
        }
        let Ok(target) = fs::canonicalize(path.parent().unwrap().join(reference)) else {
            return failure(404);
        };
        if !plain(&target).starts_with(&format!("{}\\", plain(path.parent().unwrap())))
            || ![
                "png", "apng", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "avif", "svg", "ico",
            ]
            .contains(&extension(&target).as_str())
        {
            return failure(403);
        }
        path = target;
    }
    let Ok(mut file) = fs::File::open(&path) else {
        return failure(404);
    };
    let Ok(metadata) = file.metadata() else {
        return failure(404);
    };
    let length = metadata.len();
    let mut start = 0;
    let mut end = length.saturating_sub(1);
    let mut status = 200;
    if let Some(range) = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str())
    {
        if let Some((left, right)) = range
            .strip_prefix("bytes=")
            .and_then(|value| value.split_once('-'))
        {
            if left.is_empty() {
                let Ok(suffix) = right.parse::<u64>() else {
                    return failure(416);
                };
                start = length.saturating_sub(suffix);
            } else {
                let Ok(value) = left.parse::<u64>() else {
                    return failure(416);
                };
                start = value;
                if !right.is_empty() {
                    let Ok(value) = right.parse::<u64>() else {
                        return failure(416);
                    };
                    end = value.min(end);
                }
            }
            if start >= length || end < start {
                return failure(416);
            }
            status = 206;
        } else {
            return failure(416);
        }
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return failure(500);
    }
    let size = if length == 0 { 0 } else { end - start + 1 };
    let ext = extension(&path);
    let mime = match ext.as_str() {
        "md" | "markdown" => "text/plain; charset=utf-8",
        "pdf" => "application/pdf",
        "png" | "apng" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    };
    let mut headers = Vec::new();
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        (
            "Access-Control-Allow-Origin",
            browser_origin
                .filter(|origin| {
                    request
                        .headers()
                        .iter()
                        .any(|h| h.field.equiv("Origin") && h.value.as_str() == *origin)
                })
                .unwrap_or("http://dba.localhost"),
        ),
        ("Accept-Ranges", "bytes"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        headers.push(tiny_http::Header::from_bytes(name, value).unwrap());
    }
    if status == 206 {
        headers.push(
            tiny_http::Header::from_bytes("Content-Range", format!("bytes {start}-{end}/{length}"))
                .unwrap(),
        );
    }
    tiny_http::Response::new(
        tiny_http::StatusCode(status),
        headers,
        Box::new(file.take(size)) as Box<dyn Read + Send>,
        Some(size as usize),
        None,
    )
}
fn word_available() -> bool {
    use windows_sys::Win32::System::Registry::*;
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let name: Vec<u16> = "Word.Application\\CLSID"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut key = std::ptr::null_mut();
        if unsafe {
            RegOpenKeyExW(
                HKEY_CLASSES_ROOT,
                name.as_ptr(),
                0,
                KEY_READ | view,
                &mut key,
            )
        } == 0
        {
            unsafe { RegCloseKey(key) };
            return true;
        }
    }
    false
}
fn convert_word(root: &Path, source: &Path) -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let metadata = fs::metadata(source).map_err(io_error)?;
    let signature = format!(
        "{}:{}:{}",
        plain(source),
        metadata.len(),
        metadata.last_write_time()
    );
    let cache = root.join("word-preview");
    backups::safe_dir(&cache)?;
    fs::create_dir_all(&cache).map_err(io_error)?;
    let output = cache.join(format!("{}.pdf", crypto::digest(signature)));
    if output.is_file() {
        return Ok(output);
    }
    let partial = cache.join(format!("{}.pdf", uuid::Uuid::new_v4()));
    let owner = partial.with_extension("json");
    fn script(source: &str) -> String {
        let bytes: Vec<_> = source.encode_utf16().flat_map(u16::to_le_bytes).collect();
        crypto::standard(&bytes)
    }
    let powershell =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(&powershell);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &script(include_str!("../../server/backend/word_export.ps1")),
        ])
        .env("DBA_WORD_SOURCE", source)
        .env("DBA_WORD_OUTPUT", &partial)
        .env("DBA_WORD_PID_FILE", &owner)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut process = windows::Process::spawn(&mut command)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut success = false;
    while Instant::now() < deadline {
        if let Some(status) = process.child.try_wait().map_err(io_error)? {
            success = status.success();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(process);
    if owner.exists() {
        let mut cleanup = Command::new(&powershell);
        cleanup
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &script(include_str!("../../server/backend/word_cleanup.ps1")),
            ])
            .env("DBA_WORD_PID_FILE", &owner)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut process = windows::Process::spawn(&mut cleanup)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && process.child.try_wait().map_err(io_error)?.is_none() {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = fs::remove_file(&owner);
    }
    if !success || !partial.is_file() {
        return Err(CommandError::new(
            503,
            "Microsoft Word 转换失败或超时，请确认文档未加密且 Word 可正常打开。",
        ));
    }
    let after = fs::metadata(source).map_err(io_error)?;
    if after.len() != metadata.len() || after.last_write_time() != metadata.last_write_time() {
        let _ = fs::remove_file(&partial);
        return Err(CommandError::new(
            409,
            "文件在转换时发生了变化，请重新预览。",
        ));
    }
    fs::rename(&partial, &output).map_err(io_error)?;
    Ok(output)
}
fn decode_text(bytes: &[u8], truncated: bool) -> Result<String> {
    let encoding = if bytes.starts_with(&[0xff, 0xfe]) {
        encoding_rs::UTF_16LE
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        encoding_rs::UTF_16BE
    } else {
        encoding_rs::UTF_8
    };
    if encoding == encoding_rs::UTF_8 && bytes.contains(&0) {
        return Err(CommandError::new(415, "文件不是可预览的文本。"));
    }
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut text = String::with_capacity(bytes.len() * 3 + 8);
    let (_, _, errors) = decoder.decode_to_string(bytes, &mut text, !truncated);
    if errors && encoding == encoding_rs::UTF_8 {
        let (value, _, errors) = encoding_rs::GB18030.decode(bytes);
        if errors {
            return Err(CommandError::new(415, "无法识别文件编码。"));
        }
        return Ok(value.into_owned());
    }
    if errors {
        return Err(CommandError::new(415, "无法识别文件编码。"));
    }
    Ok(text)
}
fn docx_text(path: &Path) -> Result<String> {
    let bytes = backups::read_bounded(path, 16 * 1024 * 1024)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|_| crypto::error("文档无法读取。"))?;
    let entry = archive
        .by_name("word/document.xml")
        .map_err(|_| crypto::error("文档正文不存在。"))?;
    if entry.size() > 2 * 1024 * 1024 {
        return Err(CommandError::new(413, "文档正文过大，请使用快捷打开。"));
    }
    let mut xml = Vec::new();
    entry
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut xml)
        .map_err(io_error)?;
    if xml.len() > 2 * 1024 * 1024 {
        return Err(CommandError::new(413, "文档正文过大。"));
    }
    let declaration = xml
        .iter()
        .filter(|b| **b != 0)
        .map(u8::to_ascii_uppercase)
        .collect::<Vec<_>>();
    if declaration.windows(9).any(|v| v == b"<!DOCTYPE")
        || declaration.windows(8).any(|v| v == b"<!ENTITY")
    {
        return Err(CommandError::new(415, "文档包含不支持的 XML 声明。"));
    }
    let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
    let mut text = String::new();
    let mut in_text = false;
    loop {
        match reader
            .read_event()
            .map_err(|_| crypto::error("文档 XML 无法读取。"))?
        {
            quick_xml::events::Event::Start(event) => {
                if event.local_name().as_ref() == b"t" {
                    in_text = true;
                }
            }
            quick_xml::events::Event::End(event) => match event.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => text.push('\n'),
                _ => {}
            },
            quick_xml::events::Event::Empty(event) => match event.local_name().as_ref() {
                b"tab" => text.push('\t'),
                b"br" => text.push('\n'),
                _ => {}
            },
            quick_xml::events::Event::Text(event) if in_text => {
                let value = event
                    .decode()
                    .map_err(|_| crypto::error("文档文本无效。"))?;
                text.push_str(
                    &quick_xml::escape::unescape(&value)
                        .map_err(|_| crypto::error("文档文本无效。"))?,
                );
            }
            quick_xml::events::Event::DocType(_) => {
                return Err(crypto::error("不支持文档类型声明。"))
            }
            quick_xml::events::Event::Eof => break,
            _ => {}
        }
    }
    Ok(text.trim_end().into())
}
fn existing_paths(conn: &Connection) -> Result<HashSet<String>> {
    let mut paths = HashSet::new();
    for (table, column) in [
        ("resources", "path"),
        ("articles", "file_path"),
        ("scripts", "file_path"),
    ] {
        let mut statement =
            conn.prepare(&format!("SELECT {column} FROM {table} WHERE {column}!=''"))?;
        for path in statement.query_map([], |r| r.get::<_, String>(0))? {
            paths.insert(plain(Path::new(&path?)));
        }
    }
    Ok(paths)
}
fn rules() -> Value {
    serde_json::from_str(include_str!("../../server/backend/scan_rules.json"))
        .expect("valid scan rules")
}
fn classify(path: &Path, rules: &Value) -> &'static str {
    let ext = format!(".{}", extension(path));
    for (key, kind) in [
        ("INSTALLER_EXTS", "resource"),
        ("DOC_EXTS", "article"),
        ("SCRIPT_EXTS", "script"),
    ] {
        if rules[key]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == &ext)
        {
            return kind;
        }
    }
    ""
}
fn proposal(path: &Path, rules: &Value) -> Value {
    let parts: Vec<_> = path
        .components()
        .map(|p| p.as_os_str().to_string_lossy().into_owned())
        .collect();
    let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
    let mut db = "其他".to_owned();
    'database: for part in &parts {
        for pair in rules["DB_MAP"].as_array().unwrap() {
            if part.to_lowercase().contains(pair[0].as_str().unwrap()) {
                db = pair[1].as_str().unwrap().into();
                break 'database;
            }
        }
    }
    let kind = classify(path, rules);
    let mut item = json!({"kind":kind,"name":path.file_stem().unwrap().to_string_lossy(),"path":path,"size_mb":(fs::metadata(path).map_or(0.0,|m|m.len() as f64)/10485.76).round()/100.0,"selected":true,"db_type":db});
    if kind == "resource" {
        item["res_kind"] = json!(if ["msi", "exe", "bin", "iso", "rpm", "deb", "apk", "dmg"]
            .contains(&extension(path).as_str())
        {
            "安装包"
        } else {
            "其他"
        });
    }
    if kind == "script" {
        'script: for rule in rules["SCRIPT_RULES"].as_array().unwrap() {
            for keyword in rule[0].as_array().unwrap() {
                if name.contains(keyword.as_str().unwrap()) {
                    item["db_type"] = rule[1].clone();
                    break 'script;
                }
            }
        }
    }
    if kind == "article" {
        let mut category = "学习笔记".to_owned();
        let mut found = false;
        'category: for part in &parts {
            for pair in rules["DIR_CATEGORY_MAP"].as_array().unwrap() {
                if part == pair[0].as_str().unwrap() {
                    category = pair[1].as_str().unwrap().into();
                    found = true;
                    break 'category;
                }
            }
        }
        if !found {
            for rule in rules["CATEGORY_RULES"].as_array().unwrap() {
                if regex::RegexBuilder::new(rule[0].as_str().unwrap())
                    .case_insensitive(true)
                    .build()
                    .is_ok_and(|regex| regex.is_match(&path.to_string_lossy()))
                {
                    category = rule[1].as_str().unwrap().into();
                    break;
                }
            }
        }
        let mut tags = vec![db];
        for pair in rules["TAG_KEYWORDS"].as_array().unwrap() {
            let tag = pair[1].as_str().unwrap().to_owned();
            if name.contains(pair[0].as_str().unwrap()) && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        tags.truncate(5);
        item["category"] = json!(category);
        item["tags"] = json!(tags);
    }
    item
}
fn walk(
    files: &Files,
    path: &Path,
    depth: usize,
    rules: &Value,
    known: &HashSet<String>,
    seen: &mut HashSet<String>,
    items: &mut Vec<Value>,
    indexed: &mut Value,
) -> Result<()> {
    for entry in fs::read_dir(path).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(io_error)?;
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if metadata.is_dir() {
            if depth < 6
                && !name.starts_with('.')
                && !rules["SKIP_DIRS"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == &name)
            {
                walk(files, &path, depth + 1, rules, known, seen, items, indexed)?;
            }
            continue;
        }
        if name.starts_with("~$") || name == "desktop.ini" {
            continue;
        }
        let kind = classify(&path, rules);
        if kind.is_empty() {
            continue;
        }
        files.resolve(&path.to_string_lossy(), false)?;
        if !seen.insert(plain(&path)) {
            continue;
        }
        if known.contains(&plain(&path)) {
            indexed[kind] = json!(indexed[kind].as_u64().unwrap_or(0) + 1);
        } else {
            items.push(proposal(&path, rules));
        }
        if items.len() > 100_000 {
            return Err(CommandError::new(413, "目录包含过多文件，请缩小扫描范围。"));
        }
    }
    Ok(())
}
pub fn request(
    conn: &Connection,
    state: &mut RuntimeData,
    _user: i64,
    url: &tauri::Url,
    method: &str,
    body: &Value,
) -> Result<Value> {
    match (method, url.path()) {
        ("POST", "/api/launcher/pick-folder") => {
            let mut picker =
                rfd::FileDialog::new().set_title(body["title"].as_str().unwrap_or("选择文件夹"));
            if let Some(initial) = body["initial_dir"]
                .as_str()
                .and_then(|raw| state.files.resolve(raw, true).ok())
            {
                picker = picker.set_directory(initial);
            }
            if let Some(selected) = picker.pick_folder() {
                let path = state.files.enroll(&selected)?;
                Ok(json!({"ok":true,"path":path}))
            } else {
                Ok(json!({"ok":false,"path":"","reason":"cancelled"}))
            }
        }
        ("POST", "/api/launcher/path") => {
            let raw = crypto::text(body, "path")?;
            let mode = body["mode"].as_str().unwrap_or("open");
            if !["open", "folder", "edit"].contains(&mode) {
                return Err(CommandError::new(403, "本机动作未获允许。"));
            }
            state.files.require(mode)?;
            if raw.starts_with("http://") || raw.starts_with("https://") {
                if mode != "open" {
                    return Err(crypto::error("网址仅支持打开动作。"));
                }
                windows::open(raw)?;
                return Ok(json!({"ok":true,"action":"browser","path":raw}));
            }
            let path = state.files.resolve(raw, Path::new(raw).is_dir())?;
            if mode == "edit" {
                if !path.is_file() {
                    return Err(crypto::error("路径不是文件。"));
                }
                let editor = std::env::var_os("DBA_EDITOR")
                    .map(PathBuf::from)
                    .filter(|p| p.is_file())
                    .unwrap_or_else(|| {
                        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default())
                            .join("System32/notepad.exe")
                    });
                use std::os::windows::process::CommandExt;
                Command::new(editor)
                    .arg(&path)
                    .creation_flags(0x08000000)
                    .spawn()
                    .map_err(io_error)?;
            } else if mode == "folder" {
                windows::open(&path.parent().unwrap_or(&path).to_string_lossy())?;
            } else {
                windows::open(&path.to_string_lossy())?;
            }
            Ok(json!({"ok":true,"action":mode,"path":path}))
        }
        ("POST", "/api/scan/run") => {
            state.files.require("scan")?;
            let paths = body["paths"]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| crypto::error("请选择扫描目录。"))?;
            let known = existing_paths(conn)?;
            let mut seen = HashSet::new();
            let mut items = Vec::new();
            let mut indexed = json!({"resource":0,"article":0,"script":0});
            let mut dirs = Vec::new();
            let rules = rules();
            for raw in paths {
                let dir = state.files.resolve(
                    raw.as_str().ok_or_else(|| crypto::error("路径无效。"))?,
                    true,
                )?;
                walk(
                    &state.files,
                    &dir,
                    0,
                    &rules,
                    &known,
                    &mut seen,
                    &mut items,
                    &mut indexed,
                )?;
                dirs.push(dir);
            }
            Ok(
                json!({"scanned_dirs":dirs,"proposed":items.len(),"items":items,"already_indexed":indexed}),
            )
        }
        ("POST", "/api/scan/commit") => {
            state.files.require("scan")?;
            let items = body["items"]
                .as_array()
                .ok_or_else(|| crypto::error("导入条目无效。"))?;
            let rules = rules();
            let mut known = existing_paths(conn)?;
            let mut counts = json!({"resource":0,"article":0,"script":0,"skipped":0});
            for item in items {
                let path = state.files.resolve(crypto::text(item, "path")?, false)?;
                let kind = crypto::text(item, "kind")?;
                if classify(&path, &rules) != kind {
                    return Err(crypto::error("文件类型与导入类型不匹配。"));
                }
                if !known.insert(plain(&path)) {
                    counts["skipped"] = json!(counts["skipped"].as_u64().unwrap() + 1);
                    continue;
                }
                let name = crypto::text(item, "name")?;
                let db = item["db_type"].as_str().unwrap_or("其他");
                let tags = item["tags"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                let path = path.to_string_lossy();
                match kind {
                    "resource" => {
                        conn.execute("INSERT INTO resources(name,kind,path,size_mb,category,notes,wb_db,tags) VALUES(?1,?2,?3,?4,'扫描入库',?5,?6,?7)",params![name,item["res_kind"].as_str().unwrap_or("其他"),path,item["size_mb"].as_f64().unwrap_or(0.0),item["notes"].as_str().unwrap_or(""),db,tags])?;
                    }
                    "article" => {
                        conn.execute("INSERT INTO articles(title,summary,content,category,file_path,wb_db,tags) VALUES(?1,'','',?2,?3,?4,?5)",params![name,item["category"].as_str().unwrap_or("学习笔记"),path,db,tags])?;
                    }
                    "script" => {
                        // Directory import indexes the source file without copying its contents.
                        conn.execute("INSERT INTO scripts(title,description,db_type,content,file_path) VALUES(?1,'扫描入库',?2,'',?3)",params![name,db,path])?;
                    }
                    _ => return Err(crypto::error("导入类型无效。")),
                }
                counts[kind] = json!(counts[kind].as_u64().unwrap() + 1);
            }
            Ok(json!({"ok":true,"imported":counts}))
        }
        ("GET", path) if path.ends_with("/visual-preview") || path.ends_with("/file-preview") => {
            let parts: Vec<_> = path.trim_matches('/').split('/').collect();
            if parts.len() != 4 || !["scripts", "articles"].contains(&parts[1]) {
                return Err(CommandError::new(404, "记录不存在。"));
            }
            let id = parts[2]
                .parse::<i64>()
                .map_err(|_| crypto::error("记录标识无效。"))?;
            let record = query_rows(
                conn,
                &format!("SELECT file_path FROM {} WHERE id=?1", parts[1]),
                [id],
            )?
            .pop()
            .ok_or_else(|| CommandError::new(404, "记录不存在。"))?;
            let target = state
                .files
                .resolve(crypto::text(&record, "file_path")?, false)?;
            state.files.require("open")?;
            if parts[3] == "visual-preview" {
                state.files.visual(target)
            } else {
                let ext = extension(&target);
                if ext == "docx" {
                    let content = docx_text(&target)?;
                    return Ok(
                        json!({"filename":target.file_name().unwrap().to_string_lossy(),"content":content,"truncated":false}),
                    );
                }
                if ![
                    "sql", "sh", "py", "ps1", "bat", "cmd", "txt", "md", "markdown", "log", "json",
                    "yaml", "yml", "xml", "csv", "ini", "conf", "cfg", "html", "htm",
                ]
                .contains(&ext.as_str())
                {
                    return Err(CommandError::new(
                        415,
                        "文件不是支持的文本格式，请使用原文件预览。",
                    ));
                }
                let mut file = fs::File::open(&target).map_err(io_error)?;
                let mut bytes = Vec::new();
                file.by_ref()
                    .take(512 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(io_error)?;
                let truncated = bytes.len() > 512 * 1024;
                bytes.truncate(512 * 1024);
                let content = decode_text(&bytes, truncated)?;
                Ok(
                    json!({"filename":target.file_name().unwrap().to_string_lossy(),"content":content,"truncated":truncated}),
                )
            }
        }
        _ => Err(CommandError::new(404, "不支持此本机操作。")),
    }
}
