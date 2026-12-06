//! Account sign-in and browser-redirect linking for ConsLab.
//!
//! Uses a loopback HTTP callback (`127.0.0.1:0`) and the system `curl`
//! binary (matching [`crate::updates`], so ConsLab carries no extra
//! network library) to connect the desktop editor to a website account.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::egui;
use crate::i18n::tr;
use crate::settings::UiSettings;

const DEFAULT_SITE_URL: &str = "https://conslab.rickycontiga14.workers.dev";
const DEFAULT_API_URL: &str = "https://conslab-backend-production.up.railway.app";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REQUEST_LINE: usize = 4096;

static STATE_SEQ: AtomicU64 = AtomicU64::new(1);

fn default_api_url() -> String {
    DEFAULT_API_URL.to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSession {
    pub name: String,
    pub email: String,
    pub token: String,
    pub site_url: String,
    #[serde(default = "default_api_url")]
    pub api_url: String,
}

enum FlowOutcome {
    SignedIn(AccountSession),
    Error(String),
}

enum FlowState {
    Idle,
    Waiting {
        connect_url: String,
        cancel: Arc<AtomicBool>,
        rx: mpsc::Receiver<FlowOutcome>,
    },
    Error(String),
}

pub(crate) struct AccountState {
    pub(crate) session: Option<AccountSession>,
    flow: FlowState,
}

impl AccountState {
    pub(crate) fn new(saved: Option<AccountSession>) -> Self {
        Self {
            session: saved,
            flow: FlowState::Idle,
        }
    }

    pub(crate) fn is_waiting(&self) -> bool {
        matches!(self.flow, FlowState::Waiting { .. })
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match &self.flow {
            FlowState::Error(msg) => Some(msg.as_str()),
            _ => None,
        }
    }

    pub(crate) fn waiting_url(&self) -> Option<&str> {
        match &self.flow {
            FlowState::Waiting { connect_url, .. } => Some(connect_url.as_str()),
            _ => None,
        }
    }

    /// Starts the browser-redirect sign-in (or switch-account) flow.
    pub(crate) fn start_login(&mut self, ctx: &egui::Context, switch_account: bool) {
        self.cancel();

        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(err) => {
                self.flow = FlowState::Error(format!(
                    "{}: {err}",
                    tr("Could not start local sign-in callback")
                ));
                return;
            }
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                self.flow = FlowState::Error(format!(
                    "{}: {err}",
                    tr("Could not read local sign-in port")
                ));
                return;
            }
        };
        if let Err(err) = listener.set_nonblocking(true) {
            self.flow = FlowState::Error(format!(
                "{}: {err}",
                tr("Could not configure local sign-in listener")
            ));
            return;
        }

        let site_url = site_base_url();
        let api_url = api_base_url();
        let state = generate_state();
        let mut connect_url = format!("{site_url}/?connect=1&port={port}&state={state}");
        if switch_account {
            connect_url.push_str("&switch=1");
        }

        ctx.open_url(egui::OpenUrl::new_tab(connect_url.clone()));

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();

        std::thread::spawn(move || {
            let outcome =
                run_callback_listener(listener, &site_url, &api_url, &state, &cancel_bg);
            if !cancel_bg.load(Ordering::Relaxed)
                && let Some(msg) = outcome
            {
                let _ = tx.send(msg);
                ctx_bg.request_repaint();
            }
        });

        self.flow = FlowState::Waiting {
            connect_url,
            cancel,
            rx,
        };
    }

    /// Cancels an in-progress browser sign-in.
    pub(crate) fn cancel(&mut self) {
        if let FlowState::Waiting { cancel, .. } = &self.flow {
            cancel.store(true, Ordering::Relaxed);
        }
        self.flow = FlowState::Idle;
    }

    /// Polls the background callback listener; returns `true` when settings
    /// changed and should be saved.
    pub(crate) fn poll(&mut self, settings: &mut UiSettings) -> bool {
        let received = match &self.flow {
            FlowState::Waiting { rx, .. } => rx.try_recv().ok(),
            _ => None,
        };
        let Some(outcome) = received else {
            return false;
        };
        match outcome {
            FlowOutcome::SignedIn(session) => {
                self.session = Some(session.clone());
                settings.account = Some(session);
                self.flow = FlowState::Idle;
                true
            }
            FlowOutcome::Error(msg) => {
                self.flow = FlowState::Error(msg);
                false
            }
        }
    }

    /// Signs out locally and revokes the token on the website in the background.
    pub(crate) fn logout(&mut self, settings: &mut UiSettings) {
        self.cancel();
        settings.account = None;
        if let Some(session) = self.session.take() {
            std::thread::spawn(move || {
                let url = format!("{}/api/auth/logout", session.api_url);
                let _ = curl()
                    .args([
                        "-sS",
                        "--max-time",
                        "5",
                        "-X",
                        "POST",
                        "-H",
                        &format!("Authorization: Bearer {}", session.token),
                        &url,
                    ])
                    .output();
            });
        }
    }
}

fn site_base_url() -> String {
    let raw = std::env::var("CONSLAB_SITE_URL")
        .or_else(|_| std::env::var("BANANAV_SITE_URL"))
        .unwrap_or_else(|_| DEFAULT_SITE_URL.to_string());
    raw.trim().trim_end_matches('/').to_string()
}

fn api_base_url() -> String {
    let raw = std::env::var("CONSLAB_API_URL")
        .or_else(|_| std::env::var("BANANAV_API_URL"))
        .unwrap_or_else(|_| DEFAULT_API_URL.to_string());
    raw.trim().trim_end_matches('/').to_string()
}

/// The system's `curl`, its console window hidden on Windows.
fn curl() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::path::PathBuf;
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut c = Command::new(PathBuf::from(root).join("System32").join("curl.exe"));
        const NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(NO_WINDOW);
        c
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/curl")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Command::new("curl")
    }
}

fn generate_state() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = u128::from(std::process::id());
    let seq = u128::from(STATE_SEQ.fetch_add(1, Ordering::Relaxed));
    format!("{nanos:016x}{pid:08x}{seq:08x}")
}

fn run_callback_listener(
    listener: TcpListener,
    site_url: &str,
    api_url: &str,
    expected_state: &str,
    cancel: &AtomicBool,
) -> Option<FlowOutcome> {
    let deadline = Instant::now() + CALLBACK_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if Instant::now() >= deadline {
            return Some(FlowOutcome::Error(
                tr("Sign-in timed out waiting for the browser.").to_string(),
            ));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(outcome) =
                    handle_callback_connection(stream, site_url, api_url, expected_state)
                {
                    return Some(outcome);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                return Some(FlowOutcome::Error(format!(
                    "{}: {err}",
                    tr("Sign-in callback failed")
                )));
            }
        }
    }
}

fn handle_callback_connection(
    mut stream: TcpStream,
    site_url: &str,
    api_url: &str,
    expected_state: &str,
) -> Option<FlowOutcome> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(cloned) = stream.try_clone() else {
        return None;
    };
    let mut reader = BufReader::new(cloned);
    let mut request_line = String::new();
    let bytes = reader.read_line(&mut request_line).ok()?;
    if bytes == 0 || bytes > MAX_REQUEST_LINE {
        return None;
    }

    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path == "/favicon.ico" {
        let _ = write_html_response(&mut stream, "404 Not Found", "Not found");
        return None;
    }
    if path != "/callback" {
        let _ = write_html_response(&mut stream, "400 Bad Request", "Invalid callback path.");
        return None;
    }

    let mut code = None;
    let mut state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "code" {
                code = Some(v);
            } else if k == "state" {
                state = Some(v);
            }
        }
    }

    let (Some(code), Some(state)) = (code, state) else {
        let _ = write_html_response(
            &mut stream,
            "400 Bad Request",
            "Missing authorization code. You can close this tab.",
        );
        return Some(FlowOutcome::Error(
            tr("Browser callback was missing the sign-in code.").to_string(),
        ));
    };

    if state != expected_state {
        let _ = write_html_response(
            &mut stream,
            "400 Bad Request",
            "Sign-in state mismatch. Please try again from ConsLab.",
        );
        return Some(FlowOutcome::Error(
            tr("Sign-in state mismatch.").to_string(),
        ));
    }

    match exchange_code(site_url, api_url, code, state) {
        Ok(session) => {
            let body = format!(
                "<!doctype html><html><body style=\"font-family:sans-serif;padding:40px;background:#111;color:#f4f4f2\"><h2>Signed in as {}</h2><p>You can close this tab and return to ConsLab.</p></body></html>",
                escape_html(&session.name)
            );
            let _ = write_html_response(&mut stream, "200 OK", &body);
            Some(FlowOutcome::SignedIn(session))
        }
        Err(err) => {
            let body = format!(
                "<!doctype html><html><body style=\"font-family:sans-serif;padding:40px;background:#111;color:#f4f4f2\"><h2>Sign-in failed</h2><p>{}</p></body></html>",
                escape_html(&err)
            );
            let _ = write_html_response(&mut stream, "502 Bad Gateway", &body);
            Some(FlowOutcome::Error(err))
        }
    }
}

#[derive(Serialize)]
struct ExchangeRequest<'a> {
    code: &'a str,
    state: &'a str,
}

#[derive(Deserialize)]
struct ExchangeResponse {
    token: String,
    user: ExchangeUser,
}

#[derive(Deserialize)]
struct ExchangeUser {
    name: String,
    email: String,
}

fn exchange_code(
    site_url: &str,
    api_url: &str,
    code: &str,
    state: &str,
) -> Result<AccountSession, String> {
    let payload = serde_json::to_string(&ExchangeRequest { code, state })
        .map_err(|e| format!("Failed to encode sign-in request: {e}"))?;
    let url = format!("{api_url}/api/auth/desktop/exchange");
    let out = curl()
        .args([
            "-sS",
            "--fail-with-body",
            "--max-time",
            "10",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-d",
            &payload,
            &url,
        ])
        .output()
        .map_err(|e| format!("Could not run curl to finish sign-in: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let detail = if !stdout.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!("Website rejected sign-in: {detail}"));
    }

    let parsed: ExchangeResponse = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Invalid sign-in response from website: {e}"))?;

    Ok(AccountSession {
        name: parsed.user.name,
        email: parsed.user.email,
        token: parsed.token,
        site_url: site_url.to_string(),
        api_url: api_url.to_string(),
    })
}

fn write_html_response(stream: &mut TcpStream, status: &str, html: &str) -> std::io::Result<()> {
    let bytes = html.as_bytes();
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
