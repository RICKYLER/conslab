mod auth;
mod data;

use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use auth::{AuthError, AuthStore};
use serde::{Deserialize, Serialize};

const DEFAULT_PORT: u16 = 8765;
const MAX_REQUEST_LINE: usize = 8192;
const MAX_BODY_BYTES: usize = 16 * 1024;
const SESSION_COOKIE_NAME: &str = "conslab_session";

fn main() -> io::Result<()> {
    let port = env::var("PORT")
        .or_else(|_| env::var("CONSLAB_SITE_PORT"))
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);

    let dist_dir = resolve_dist_dir();
    let auth_path = env::var("CONSLAB_AUTH_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("./data/auth.json"));
    let auth_store = Arc::new(
        AuthStore::load(auth_path).map_err(|e| io::Error::other(format!("auth init: {e}")))?,
    );

    let addr = format!("0.0.0.0:{port}");
    let listener = TcpListener::bind(&addr)?;
    match &dist_dir {
        Some(dir) => println!(
            "ConsLab Rust site server listening on http://localhost:{port} (serving {})",
            dir.display()
        ),
        None => println!(
            "ConsLab Rust site server listening on http://localhost:{port} (API-only mode)"
        ),
    }

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let dir = dist_dir.clone();
                let auth = Arc::clone(&auth_store);
                thread::spawn(move || {
                    if let Err(err) = handle_connection(stream, dir.as_deref(), &auth) {
                        eprintln!("connection error: {err}");
                    }
                });
            }
            Err(err) => eprintln!("accept error: {err}"),
        }
    }

    Ok(())
}

fn resolve_dist_dir() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("CONSLAB_SITE_DIST") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return fs::canonicalize(p).ok();
        }
    }

    let candidates = [
        PathBuf::from("./dist"),
        PathBuf::from("../frontend/dist"),
        PathBuf::from("site/frontend/dist"),
        PathBuf::from("frontend/dist"),
    ];
    for candidate in candidates {
        if candidate.is_dir() {
            return fs::canonicalize(candidate).ok();
        }
    }

    None
}

fn handle_connection(
    mut stream: TcpStream,
    dist_dir: Option<&Path>,
    auth_store: &AuthStore,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    let bytes = reader.read_line(&mut request_line)?;
    if bytes == 0 || bytes > MAX_REQUEST_LINE {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");

    let mut content_length: usize = 0;
    let mut cookie_header = String::new();
    let mut auth_header = String::new();
    let mut origin_header = String::new();
    let mut forwarded_https = false;

    // Drain headers (bounded to prevent slowloris/unbounded reads).
    for _ in 0..128 {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse::<usize>().unwrap_or(0);
            } else if name.eq_ignore_ascii_case("cookie") {
                cookie_header = value.to_string();
            } else if name.eq_ignore_ascii_case("authorization") {
                auth_header = value.to_string();
            } else if name.eq_ignore_ascii_case("origin") {
                origin_header = value.to_string();
            } else if name.eq_ignore_ascii_case("x-forwarded-proto") {
                forwarded_https = value.eq_ignore_ascii_case("https");
            }
        }
    }

    let origin = (!origin_header.is_empty()).then_some(origin_header.as_str());
    let secure_cookie = forwarded_https || origin.is_some_and(|o| o.starts_with("https://"));

    if method == "OPTIONS" {
        return write_response_with_headers(
            &mut stream,
            "204 No Content",
            "text/plain; charset=utf-8",
            b"",
            true,
            None,
            origin,
        );
    }

    if method != "GET" && method != "HEAD" && method != "POST" {
        return write_response_with_headers(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"Method Not Allowed",
            false,
            None,
            origin,
        );
    }

    let path_only = raw_target.split('?').next().unwrap_or("/");
    let head_only = method == "HEAD";

    if method == "POST" {
        if content_length > MAX_BODY_BYTES {
            return write_json_error(&mut stream, "413 Payload Too Large", "Request body too large.", origin);
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body)?;
        }
        let token = extract_token(&cookie_header, &auth_header);
        return handle_post(
            &mut stream,
            path_only,
            &body,
            token.as_deref(),
            auth_store,
            origin,
            secure_cookie,
        );
    }

    match path_only {
        "/api/health" => write_response_with_headers(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            br#"{"status":"ok","service":"conslab-site-server"}"#,
            head_only,
            None,
            origin,
        ),
        "/api/site" => {
            let payload = serde_json::to_vec(&live_site_data())
                .map_err(|e| io::Error::other(format!("serialize error: {e}")))?;
            write_response_with_headers(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                head_only,
                None,
                origin,
            )
        }
        "/api/auth/me" => {
            let token = extract_token(&cookie_header, &auth_header).unwrap_or_default();
            match auth_store.user_for_token(&token) {
                Ok(user) => write_json(&mut stream, "200 OK", &UserEnvelope { user }, None, origin),
                Err(err) => write_auth_error(&mut stream, err, origin),
            }
        }
        _ => match dist_dir {
            Some(dir) => serve_static(&mut stream, dir, path_only, head_only),
            None => write_response(
                &mut stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                b"Not Found",
                head_only,
            ),
        },
    }
}

#[derive(Deserialize)]
struct RegisterRequest {
    name: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct DesktopAuthorizeRequest {
    port: u16,
    state: String,
}

#[derive(Deserialize)]
struct DesktopExchangeRequest {
    code: String,
    state: String,
}

#[derive(Serialize)]
struct UserEnvelope {
    user: auth::PublicUser,
}

#[derive(Serialize)]
struct DesktopAuthorizeResponse {
    code: String,
    redirect_url: String,
}

#[derive(Serialize)]
struct DesktopExchangeResponse {
    token: String,
    user: auth::PublicUser,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    error: &'a str,
}

fn handle_post(
    stream: &mut TcpStream,
    path: &str,
    body: &[u8],
    token: Option<&str>,
    auth_store: &AuthStore,
    origin: Option<&str>,
    secure_cookie: bool,
) -> io::Result<()> {
    match path {
        "/api/auth/register" => {
            let req: RegisterRequest = match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(_) => return write_json_error(stream, "400 Bad Request", "Invalid JSON payload.", origin),
            };
            match auth_store.register(&req.name, &req.email, &req.password) {
                Ok((user, session)) => {
                    let cookie = session_cookie(&session, false, secure_cookie);
                    write_json(stream, "201 Created", &UserEnvelope { user }, Some(&cookie), origin)
                }
                Err(err) => write_auth_error(stream, err, origin),
            }
        }
        "/api/auth/login" => {
            let req: LoginRequest = match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(_) => return write_json_error(stream, "400 Bad Request", "Invalid JSON payload.", origin),
            };
            match auth_store.login(&req.email, &req.password) {
                Ok((user, session)) => {
                    let cookie = session_cookie(&session, false, secure_cookie);
                    write_json(stream, "200 OK", &UserEnvelope { user }, Some(&cookie), origin)
                }
                Err(err) => write_auth_error(stream, err, origin),
            }
        }
        "/api/auth/logout" => {
            if let Some(t) = token {
                let _ = auth_store.logout(t);
            }
            let cookie = session_cookie("", true, secure_cookie);
            write_response_with_headers(
                stream,
                "200 OK",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
                false,
                Some(&cookie),
                origin,
            )
        }
        "/api/auth/desktop/authorize" => {
            let Some(t) = token else {
                return write_json_error(stream, "401 Unauthorized", "Please sign in first.", origin);
            };
            let req: DesktopAuthorizeRequest = match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(_) => return write_json_error(stream, "400 Bad Request", "Invalid JSON payload.", origin),
            };
            match auth_store.create_desktop_code(t, req.port, &req.state) {
                Ok(code) => {
                    let redirect_url = format!(
                        "http://127.0.0.1:{}/callback?code={}&state={}",
                        req.port, code, req.state
                    );
                    write_json(
                        stream,
                        "200 OK",
                        &DesktopAuthorizeResponse { code, redirect_url },
                        None,
                        origin,
                    )
                }
                Err(err) => write_auth_error(stream, err, origin),
            }
        }
        "/api/auth/desktop/exchange" => {
            let req: DesktopExchangeRequest = match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(_) => return write_json_error(stream, "400 Bad Request", "Invalid JSON payload.", origin),
            };
            match auth_store.exchange_desktop_code(&req.code, &req.state) {
                Ok((user, app_token)) => write_json(
                    stream,
                    "200 OK",
                    &DesktopExchangeResponse {
                        token: app_token,
                        user,
                    },
                    None,
                    origin,
                ),
                Err(err) => write_auth_error(stream, err, origin),
            }
        }
        _ => write_json_error(stream, "404 Not Found", "Not Found", origin),
    }
}

fn extract_token(cookie_header: &str, auth_header: &str) -> Option<String> {
    if let Some(bearer) = auth_header.strip_prefix("Bearer ").or_else(|| auth_header.strip_prefix("bearer ")) {
        let t = bearer.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    for part in cookie_header.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            if k.trim() == SESSION_COOKIE_NAME {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn session_cookie(token: &str, clear: bool, secure: bool) -> String {
    let attrs = if secure {
        "HttpOnly; Path=/; SameSite=None; Secure"
    } else {
        "HttpOnly; Path=/; SameSite=Lax"
    };
    if clear {
        format!("{SESSION_COOKIE_NAME}=; {attrs}; Max-Age=0")
    } else {
        format!("{SESSION_COOKIE_NAME}={token}; {attrs}; Max-Age=2592000")
    }
}

fn write_json<T: Serialize>(
    stream: &mut TcpStream,
    status: &str,
    payload: &T,
    set_cookie: Option<&str>,
    origin: Option<&str>,
) -> io::Result<()> {
    let body = serde_json::to_vec(payload)
        .map_err(|e| io::Error::other(format!("serialize error: {e}")))?;
    write_response_with_headers(
        stream,
        status,
        "application/json; charset=utf-8",
        &body,
        false,
        set_cookie,
        origin,
    )
}

fn write_auth_error(stream: &mut TcpStream, err: AuthError, origin: Option<&str>) -> io::Result<()> {
    if let AuthError::Internal(ref msg) = err {
        eprintln!("auth internal error: {msg}");
    }
    write_json_error(stream, err.status(), err.message(), origin)
}

fn write_json_error(
    stream: &mut TcpStream,
    status: &str,
    message: &str,
    origin: Option<&str>,
) -> io::Result<()> {
    write_json(stream, status, &ErrorEnvelope { error: message }, None, origin)
}

fn serve_static(
    stream: &mut TcpStream,
    dist_dir: &Path,
    req_path: &str,
    head_only: bool,
) -> io::Result<()> {
    let rel = req_path.trim_start_matches('/');
    let target = if rel.is_empty() {
        dist_dir.join("index.html")
    } else {
        dist_dir.join(rel)
    };

    if let Some(safe_file) = safe_existing_file(dist_dir, &target) {
        let body = fs::read(&safe_file)?;
        let mime = content_type(&safe_file);
        return write_response(stream, "200 OK", mime, &body, head_only);
    }

    // SPA fallback for client routes without a file extension.
    if !rel.contains('.') {
        let index = dist_dir.join("index.html");
        if let Some(safe_index) = safe_existing_file(dist_dir, &index) {
            let body = fs::read(&safe_index)?;
            return write_response(stream, "200 OK", "text/html; charset=utf-8", &body, head_only);
        }
    }

    write_response(
        stream,
        "404 Not Found",
        "text/plain; charset=utf-8",
        b"Not Found",
        head_only,
    )
}

fn safe_existing_file(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(candidate).ok()?;
    if canonical.starts_with(root) && canonical.is_file() {
        Some(canonical)
    } else {
        None
    }
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head_only: bool,
) -> io::Result<()> {
    write_response_with_headers(stream, status, mime, body, head_only, None, None)
}

fn write_response_with_headers(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head_only: bool,
    set_cookie: Option<&str>,
    origin: Option<&str>,
) -> io::Result<()> {
    let cookie_line = match set_cookie {
        Some(c) => format!("Set-Cookie: {c}\r\n"),
        None => String::new(),
    };
    let cors_lines = match origin {
        Some(o) => format!(
            "Access-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Methods: GET, POST, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\nVary: Origin\r\n"
        ),
        None => String::new(),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n{cookie_line}{cors_lines}Connection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn live_site_data() -> data::SiteData {
    static CACHE: OnceLock<Mutex<Option<(Instant, data::SiteData)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = &*guard
        && ts.elapsed() < Duration::from_secs(300)
    {
        return cached.clone();
    }

    let mut fresh = data::site_data();
    if let Some(ver) = fetch_latest_github_version() {
        apply_version_to_site_data(&mut fresh, &ver);
    }
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

fn fetch_latest_github_version() -> Option<String> {
    let out = Command::new("curl")
        .args([
            "-sI",
            "--max-time",
            "5",
            "https://github.com/RICKYLER/conslab/releases/latest",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let headers = String::from_utf8_lossy(&out.stdout);
    parse_release_version_from_headers(&headers)
}

fn parse_release_version_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("location:")
            && let Some(tag) = line.rsplit("/releases/tag/").next()
        {
            let ver = tag.trim().trim_start_matches(['v', 'V']).trim();
            if !ver.is_empty() && ver.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return Some(ver.to_string());
            }
        }
    }
    None
}

fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |v: &str| -> [u64; 3] {
        let core = v
            .trim()
            .trim_start_matches(['v', 'V'])
            .split('-')
            .next()
            .unwrap_or("");
        let mut out = [0u64; 3];
        for (slot, part) in out.iter_mut().zip(core.split('.')) {
            *slot = part.parse::<u64>().unwrap_or(0);
        }
        out
    };
    parse(a).cmp(&parse(b))
}

fn apply_version_to_site_data(site: &mut data::SiteData, ver: &str) {
    if compare_semver(ver, &site.version) != std::cmp::Ordering::Greater {
        return;
    }
    let old = site.version.clone();
    site.version = ver.to_string();
    for os in &mut site.downloads {
        for act in &mut os.actions {
            if act.href.contains(&format!("v{old}/")) {
                act.href = act
                    .href
                    .replace(&format!("v{old}/"), &format!("v{ver}/"))
                    .replace(&format!("ConsLab-{old}-"), &format!("ConsLab-{ver}-"));
            }
        }
    }
    if let Some(first) = site.releases.first_mut() {
        first.title = format!("ConsLab {ver}");
        first.url = format!("https://github.com/RICKYLER/conslab/releases/tag/v{ver}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_data_serializes_cleanly() {
        let json = serde_json::to_string(&data::site_data()).expect("valid json");
        assert!(json.contains("\"version\":\"0.4.2\""));
        assert!(json.contains("ConsLab 0.4.2"));
    }

    #[test]
    fn resolves_latest_version_from_github_redirect_and_rewrites_assets() {
        let hdr = "HTTP/2 302\r\nlocation: https://github.com/RICKYLER/conslab/releases/tag/v0.4.5\r\n";
        let ver = parse_release_version_from_headers(hdr).expect("version");
        assert_eq!(ver, "0.4.5");

        let mut s = data::site_data();
        apply_version_to_site_data(&mut s, &ver);
        assert_eq!(s.version, "0.4.5");
        assert!(s.downloads[0].actions[0].href.contains("v0.4.5/ConsLab-0.4.5-windows-x64-setup.exe"));
        assert_eq!(s.releases[0].title, "ConsLab 0.4.5");
    }

    #[test]
    fn path_traversal_is_blocked() {
        let tmp = env::temp_dir();
        let outside = Path::new("/etc/passwd");
        assert!(safe_existing_file(&tmp, outside).is_none());
    }

    #[test]
    fn content_types_match_extensions() {
        assert_eq!(content_type(Path::new("app.js")), "application/javascript; charset=utf-8");
        assert_eq!(content_type(Path::new("logo.svg")), "image/svg+xml");
        assert_eq!(content_type(Path::new("shot.png")), "image/png");
    }
}
