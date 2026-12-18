use super::*;

type Response = tiny_http::Response<Box<dyn Read + Send>>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Pdf,
    Word,
    Slides,
    Sheet,
    Workbook,
    Text,
    Code,
    Html,
    Image,
}

impl Kind {
    pub(super) fn from_ext(ext: &str) -> Result<Self> {
        Ok(match ext {
            "pdf" => Self::Pdf,
            "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm" | "rtf" | "odt" | "wps" => Self::Word,
            "ppt" | "pptx" | "pptm" | "odp" | "dps" => Self::Slides,
            "xls" | "xlsm" | "xlt" | "xltm" | "ods" | "et" | "ett" | "csv" | "tsv" => Self::Sheet,
            "xlsx" => Self::Workbook,
            "html" | "htm" => Self::Html,
            "txt" | "log" | "bat" | "cmd" | "conf" | "cfg" | "ini" | "properties" => Self::Text,
            "sql" | "sh" | "py" | "ps1" | "json" | "xml" | "yaml" | "yml" | "js" | "ts" | "css"
            | "java" | "c" | "cpp" | "go" | "rb" | "php" => Self::Code,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif" | "svg" => Self::Image,
            _ => return Err(CommandError::new(415, "暂不支持此格式的内嵌预览。")),
        })
    }

    pub(super) fn converter(self) -> &'static str {
        match self {
            Self::Word if word_available() => "Microsoft Word",
            Self::Word | Self::Slides | Self::Sheet => "LibreOffice",
            Self::Workbook => "LuckyExcel",
            Self::Pdf => "PDF.js",
            _ => "local",
        }
    }
}

pub(super) struct Engine {
    root: PathBuf,
    home: Option<PathBuf>,
    conversion: Mutex<()>,
}

impl Engine {
    pub(super) fn new(root: &Path) -> Self {
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.join("file-viewer")));
        let home = std::env::var_os("DBA_FILE_VIEWER_HOME")
            .map(PathBuf::from)
            .into_iter()
            .chain(bundled)
            .find(|p| p.join("static/pdfjs/web/viewer.html").is_file());
        Self {
            root: root.into(),
            home,
            conversion: Mutex::new(()),
        }
    }

    fn home(&self) -> Result<&Path> {
        self.home
            .as_deref()
            .ok_or_else(|| CommandError::new(503, "内置文件预览组件不可用，请检查安装是否完整。"))
    }

    pub(super) fn respond(
        &self,
        path: &Path,
        parts: &[&str],
        token: &str,
        grants: &Grants,
    ) -> Response {
        let result = match parts {
            ["open"] | ["sheet"] => self.open(path, token, grants, parts[0] == "sheet"),
            _ => self.asset(parts),
        };
        match result {
            Ok(response) => response,
            Err(err) => html(format!(r#"<!doctype html><meta charset="utf-8"><p>{}</p><button onclick="location.reload()">重试</button>"#,escape(&err.message))).with_status_code(err.status),
        }
    }

    fn open(&self, path: &Path, token: &str, grants: &Grants, sheet: bool) -> Result<Response> {
        let mut kind = Kind::from_ext(&extension(path))?;
        if sheet {
            if kind != Kind::Workbook {
                return Err(CommandError::new(404, "无此预览。"));
            }
            kind = Kind::Sheet;
        }
        let name = escape(&path.file_name().unwrap().to_string_lossy());
        if kind == Kind::Image {
            return Ok(html(format!(
                r#"<!doctype html><style>body{{margin:0;display:grid;place-items:center;height:100vh}}img{{max-width:100%;max-height:100vh}}</style><img src="/preview-file/{token}/image">"#
            )));
        }
        self.home()?;
        if matches!(kind, Kind::Html | Kind::Text | Kind::Code) {
            let content = decode_text(&backups::read_bounded(path, 32 * 1024 * 1024)?, false)?;
            let mode = match kind {
                Kind::Html => "html",
                Kind::Code => "code",
                _ => "text",
            };
            return Ok(html(
                include_str!("../../resources/preview/text.html")
                    .replace("@mode@", mode)
                    .replace("@name@", &name)
                    .replace("@content@", &crypto::standard(content.as_bytes())),
            ));
        }
        if kind == Kind::Workbook {
            return Ok(html(
                include_str!("../../resources/preview/workbook.html")
                    .replace("@url@", &format!("/preview-file/{token}/source.xlsx"))
                    .replace("@name@", &name),
            ));
        }
        let mut source = token.to_owned();
        if kind != Kind::Pdf {
            let _guard = self.conversion.lock().map_err(io_error)?;
            if plain(&fs::canonicalize(path).map_err(io_error)?) != plain(path) {
                return Err(CommandError::new(403, "源文件路径已变化，请重新预览。"));
            }
            let output = if kind == Kind::Word && word_available() {
                convert_word(&self.root, path)?
            } else {
                self.convert(path, kind)?
            };
            if kind == Kind::Sheet {
                let bytes = backups::read_bounded(&output, 64 * 1024 * 1024)?;
                let data = decode_text(&bytes, false)?.replace("charset=gb2312", "charset=utf-8");
                let nonce = crypto::encoded(&crypto::random(24));
                // srcdoc has an opaque origin. Only the two bundled navigation scripts may run.
                let assets = self.home()?.join("static");
                let jquery =
                    fs::read_to_string(assets.join("js/jquery-3.6.1.min.js")).map_err(io_error)?;
                let navigation =
                    fs::read_to_string(assets.join("excel/excel.header.js")).map_err(io_error)?;
                let css = fs::read_to_string(assets.join("excel/excel.css")).map_err(io_error)?;
                let data = data.lines().collect::<String>();
                let page = format!(
                    r#"<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; script-src 'nonce-{nonce}'; base-uri 'none'">{data}<script nonce="{nonce}">{jquery}</script><script nonce="{nonce}">{navigation}</script><style>html{{background:white}}{css}</style>"#
                );
                return Ok(html(format!(
                    r#"<!doctype html><html lang="en"><style>*{{margin:0;padding:0}}html,body{{height:100%;width:100%}}</style><iframe sandbox="allow-scripts" width="100%" style="height:calc(100vh - 10px);border:0" srcdoc="{}"></iframe></html>"#,
                    escape(&page)
                )));
            }
            source = grant(grants, output)?;
        }
        Ok(html(format!(
            r#"<!doctype html><style>body{{margin:0;overflow:hidden}}iframe{{width:100%;height:100vh;border:0}}</style><iframe title="PDF" src="pdfjs/web/viewer.html?file=%2Fpreview-file%2F{source}%2Fdocument.pdf&amp;disablepresentationmode=true&amp;disableopenfile=true&amp;disableprint=true&amp;disabledownload=true&amp;disablebookmark=true&amp;disableediting=false#page=1&amp;pagemode=none"></iframe>"#
        )))
    }

    fn asset(&self, parts: &[&str]) -> Result<Response> {
        let missing = || CommandError::new(404, "阅读组件不存在。");
        if !matches!(
            parts.first(),
            Some(&("pdfjs" | "xlsx" | "excel" | "js" | "bootstrap" | "highlight"))
        ) || parts.iter().any(|p| {
            p.is_empty()
                || p.starts_with('.')
                || p.ends_with('.')
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        }) {
            return Err(missing());
        }
        let root = self.home()?.join("static");
        let file = root.join(parts.join("/"));
        if !file.is_file()
            || plain(&fs::canonicalize(&file).map_err(|_| missing())?) != plain(&file)
        {
            return Err(missing());
        }
        let mime = match extension(&file).as_str() {
            "html" if parts == ["pdfjs", "web", "viewer.html"] => "text/html; charset=utf-8",
            "html" => return Err(missing()),
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "css" => "text/css",
            "svg" => "image/svg+xml",
            "wasm" => "application/wasm",
            "json" => "application/json",
            "ftl" => "text/plain; charset=utf-8",
            "png" => "image/png",
            "gif" => "image/gif",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            _ => "application/octet-stream",
        };
        Ok(headers(
            tiny_http::Response::from_file(fs::File::open(file).map_err(io_error)?).boxed(),
            mime,
        ))
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn headers(mut response: Response, mime: &str) -> Response {
    for (name,value) in [
        ("Content-Type",mime),("X-Content-Type-Options","nosniff"),("Referrer-Policy","no-referrer"),
        ("Cache-Control","no-store"),
        ("Content-Security-Policy","default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data: blob:; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'none'"),
    ] {
        response.add_header(tiny_http::Header::from_bytes(name,value).unwrap());
    }
    response
}
fn html(body: String) -> Response {
    headers(
        tiny_http::Response::from_data(body.into_bytes()).boxed(),
        "text/html; charset=utf-8",
    )
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Engine {
    fn convert(&self, source: &Path, kind: Kind) -> Result<PathBuf> {
        use std::os::windows::fs::MetadataExt;
        let soffice = self
            .home()?
            .join("LibreOfficePortable/App/libreoffice/program/soffice.com");
        let input = fs::metadata(source).map_err(io_error)?;
        let version = fs::metadata(&soffice)
            .map_err(|_| CommandError::new(503, "缺少内置 LibreOffice 转换组件。"))?;
        let key = crypto::digest(format!(
            "v1:{}:{}:{}:{}",
            plain(source),
            input.len(),
            input.last_write_time(),
            version.last_write_time()
        ));
        let cache = self.root.join("file-viewer/cache");
        backups::safe_dir(&cache)?;
        fs::create_dir_all(&cache).map_err(io_error)?;
        let ext = if kind == Kind::Sheet { "html" } else { "pdf" };
        let output = cache.join(format!("{key}.{ext}"));
        backups::safe_dir(&output)?;
        if output.is_file() {
            return Ok(output);
        }
        let dir = cache.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).map_err(io_error)?;
        let _scratch = Scratch(dir.clone());
        let profile = dir.join("profile");
        fs::create_dir_all(profile.join("user")).map_err(io_error)?;
        fs::write(profile.join("user/registrymodifications.xcu"),r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
</oor:items>"#).map_err(io_error)?;
        let url = tauri::Url::from_directory_path(&profile).map_err(|_| CommandError::storage())?;
        // Work on a private copy so LibreOffice cannot write a lock file beside the original.
        let copy = dir.join(format!("input.{}", extension(source)));
        fs::copy(source, &copy).map_err(io_error)?;
        let filter = match kind {
            Kind::Sheet => "html:HTML (StarCalc):EmbedImages".to_string(),
            _ => {
                let module = if kind == Kind::Slides {
                    "impress"
                } else {
                    "writer"
                };
                let options = r#"{"Quality":{"type":"long","value":"80"},"MaxImageResolution":{"type":"long","value":"150"},"ExportBookmarks":{"type":"boolean","value":"true"},"ExportNotes":{"type":"boolean","value":"true"}}"#;
                format!("pdf:{module}_pdf_Export:{options}")
            }
        };
        let mut command = Command::new(&soffice);
        command
            .current_dir(&dir)
            .env("TEMP", &dir)
            .env("TMP", &dir)
            .arg(format!("-env:UserInstallation={url}"))
            .args([
                "--headless",
                "--norestore",
                "--nodefault",
                "--nofirststartwizard",
                "--convert-to",
                &filter,
                "--outdir",
            ])
            .arg(&dir)
            .arg(&copy)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut process = windows::Process::spawn(&mut command)?;
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = process.child.try_wait().map_err(io_error)? {
                break status;
            }
            if Instant::now() >= deadline {
                return Err(CommandError::new(504, "文档转换超时，请稍后重试。"));
            }
            std::thread::sleep(Duration::from_millis(80));
        };
        drop(process);
        let partial = copy.with_extension(ext);
        if !status.success() || !fs::metadata(&partial).is_ok_and(|m| m.len() > 0) {
            return Err(CommandError::new(
                422,
                "无法转换文档，请确认文件未加密、未损坏且格式正确。",
            ));
        }
        let after = fs::metadata(source).map_err(io_error)?;
        if input.len() != after.len() || input.last_write_time() != after.last_write_time() {
            return Err(CommandError::new(
                409,
                "文件在转换时发生了变化，请重新预览。",
            ));
        }
        fs::rename(partial, &output).map_err(io_error)?;
        Ok(output)
    }
}
