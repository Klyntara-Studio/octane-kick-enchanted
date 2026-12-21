//! Kick sign-in (official OAuth 2.1 with PKCE) and chat sending. Added by Octane for Kick Enchanted.
//!
//! Flow: the TV opens a tiny HTTP listener on its LAN address, builds the Kick authorize URL (shown as a QR code,
//! or opened in the TV's own browser for the remote-only option), and Kick sends the user back to the GitHub Pages
//! bridge (`docs/callback.html`), which forwards the code to `http://<tv-ip>:<port>/callback`. The code is useless
//! without the PKCE verifier, which never leaves this process. Every user brings their own Kick developer app
//! (`kick-app.json`), so no secret is shipped in this open source project.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::http::Agent;

pub const AUTHORIZE_URL: &str = "https://id.kick.com/oauth/authorize";
pub const TOKEN_URL: &str = "https://id.kick.com/oauth/token";
pub const CHAT_URL: &str = "https://api.kick.com/public/v1/chat";
pub const USERS_URL: &str = "https://api.kick.com/public/v1/users";
pub const SCOPES: &str = "user:read channel:read chat:write";
/// Kick limits a chat message to 500 characters.
pub const MAX_CHAT_CHARS: usize = 500;

/// Why a sign-in or a chat line did not go through. The app turns each into a friendly, translated sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    /// `kick-app.json` is missing or not valid: this TV has no Kick app set up.
    NoApp,
    /// No saved sign-in.
    NotSignedIn,
    /// The TV has no network address.
    NoLan,
    /// Kick could not be reached.
    Offline,
    /// Kick turned the sign-in (or its renewal) down.
    Refused,
    /// The sign-in was not finished in time.
    TimedOut,
    /// The person left the sign-in page.
    Cancelled,
    /// The saved sign-in no longer works and could not be renewed.
    Expired,
    /// Chat does not take this person's lines (followers-only chat, missing scope...).
    NotAllowed,
    /// Kick's rate limit.
    TooFast,
    /// Kick refused the text for its special characters.
    SpecialChars,
    /// Any other refusal of a chat line.
    Rejected,
    /// The channel could not be found.
    NoChannel,
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Fail::NoApp => "this TV has no Kick app set up (kick-app.json)",
            Fail::NotSignedIn => "not signed in",
            Fail::NoLan => "the TV has no network address",
            Fail::Offline => "could not reach Kick",
            Fail::Refused => "Kick did not accept the sign-in",
            Fail::TimedOut => "the sign-in took too long",
            Fail::Cancelled => "cancelled",
            Fail::Expired => "the sign-in expired",
            Fail::NotAllowed => "not allowed to chat here",
            Fail::TooFast => "too many messages too fast",
            Fail::SpecialChars => "too many special characters",
            Fail::Rejected => "Kick did not accept the message",
            Fail::NoChannel => "no such channel",
        })
    }
}

impl std::error::Error for Fail {}

impl Fail {
    /// The failure inside `e`, however many layers of context were put on it.
    pub fn of(e: &anyhow::Error) -> Option<Fail> {
        e.downcast_ref::<Fail>().copied()
    }

    /// What an HTTP answer to `POST /public/v1/chat` means.
    pub fn from_chat_status(status: u16, body: &str) -> Fail {
        match status {
            401 => Fail::Expired,
            403 => Fail::NotAllowed,
            429 => Fail::TooFast,
            400 if body.contains("SPECIAL_CHARS") => Fail::SpecialChars,
            _ => Fail::Rejected,
        }
    }
}

/// The user's own Kick developer app (`kick-app.json` in the data dir).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AppConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

impl AppConfig {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        Self::read(dir).map_err(|e| e.context(Fail::NoApp))
    }

    fn read(dir: &Path) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(dir.join("kick-app.json"))
            .map_err(|e| anyhow::anyhow!("kick-app.json not found in {}: {e}", dir.display()))?;
        let cfg: AppConfig = serde_json::from_str(&raw)?;
        anyhow::ensure!(!cfg.client_id.trim().is_empty(), "client_id is empty");
        anyhow::ensure!(!cfg.client_secret.trim().is_empty(), "client_secret is empty");
        anyhow::ensure!(cfg.redirect_uri.starts_with("https://"), "redirect_uri must be https");
        Ok(cfg)
    }
}

/// Saved sign-in (`kick-auth.json`, readable only by its owner).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds when the access token stops working.
    pub expires_at: u64,
    #[serde(default)]
    pub scope: String,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Tokens {
    /// True when the token is missing or about to expire (60 s margin).
    pub fn needs_refresh(&self) -> bool {
        self.access_token.is_empty() || now_secs() + 60 >= self.expires_at
    }

    pub fn load(dir: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(dir.join("kick-auth.json")).ok()?;
        let t: Tokens = serde_json::from_str(&raw).ok()?;
        if t.refresh_token.is_empty() && t.access_token.is_empty() {
            None
        } else {
            Some(t)
        }
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("kick-auth.json");
        let tmp = dir.join("kick-auth.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn clear(dir: &Path) {
        let _ = std::fs::remove_file(dir.join("kick-auth.json"));
    }
}

// ---------- small helpers (no extra crates) ----------

fn random_bytes(n: usize) -> anyhow::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf)
}

pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The TV's own LAN address, found without sending any packet (a UDP "connect" only picks the route).
pub fn lan_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

// ---------- the sign-in itself ----------

/// One sign-in attempt in progress.
pub struct Pending {
    pub url: String,
    pub state: String,
    verifier: String,
    pub listener: TcpListener,
    pub port: u16,
}

/// Starts a sign-in: opens the local listener and builds the Kick authorize URL.
pub fn begin(cfg: &AppConfig) -> anyhow::Result<Pending> {
    let ip = lan_ip().ok_or(Fail::NoLan)?;
    // A short, steady port is easy to type on a phone; any free one will do when those are taken.
    let listener = [8787u16, 8788, 8789, 0]
        .iter()
        .find_map(|port| TcpListener::bind(SocketAddr::new(IpAddr::V4(ip), *port)).ok())
        .ok_or_else(|| anyhow::anyhow!("could not open a port for the sign-in"))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();

    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(48)?);
    let nonce = URL_SAFE_NO_PAD.encode(random_bytes(12)?);
    let state = format!("{nonce}.{}", URL_SAFE_NO_PAD.encode(format!("{ip}:{port}")));

    let url = format!(
        "{AUTHORIZE_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
        pct_encode(&cfg.client_id),
        pct_encode(&cfg.redirect_uri),
        pct_encode(SCOPES),
        pkce_challenge(&verifier),
        pct_encode(&state),
    );
    Ok(Pending { url, state, verifier, listener, port })
}

impl Pending {
    /// The address of this TV's sign-in page on the local network (what is typed in a phone's browser when the QR code
    /// cannot be scanned): it sends whoever opens it to the same Kick address the QR code holds.
    pub fn local_url(&self) -> String {
        match self.listener.local_addr() {
            Ok(a) => format!("http://{a}"),
            Err(_) => String::new(),
        }
    }
}

/// Whether this request is for the page that starts the sign-in (`GET /`).
fn is_start_page(raw: &str) -> bool {
    let mut it = raw.lines().next().unwrap_or("").split_whitespace();
    it.next() == Some("GET") && matches!(it.next(), Some("/") | Some("/login"))
}

/// Reads `GET /callback?code=..&state=..` out of the first line of an HTTP request.
pub fn parse_callback_request(raw: &str) -> anyhow::Result<(String, String)> {
    let line = raw.lines().next().unwrap_or("");
    let mut it = line.split_whitespace();
    anyhow::ensure!(it.next() == Some("GET"), "not a GET request");
    let target = it.next().ok_or_else(|| anyhow::anyhow!("empty request"))?;
    let (path, query) = target.split_once('?').ok_or_else(|| anyhow::anyhow!("no query"))?;
    anyhow::ensure!(path == "/callback", "unexpected path");
    let (mut code, mut state) = (None, None);
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(pct_decode(v)),
                "state" => state = Some(pct_decode(v)),
                _ => {}
            }
        }
    }
    match (code, state) {
        (Some(c), Some(s)) if !c.is_empty() => Ok((c, s)),
        _ => anyhow::bail!("missing code or state"),
    }
}

const OK_PAGE: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
<body style='font-family:sans-serif;background:#0b0e0f;color:#e8eceb;padding:2rem'>\
<h2 style='color:#53fc18'>Done / Listo</h2><p>You can go back to the TV. / Ya puedes volver al TV.</p></body>";

/// Sends the browser on to Kick's sign-in (the same address as the QR code).
fn redirect(stream: &mut std::net::TcpStream, url: &str) {
    let body = format!("<a href=\"{}\">Continue with Kick</a>", url.replace('&', "&amp;"));
    let _ = write!(
        stream,
        "HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn respond(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Waits (polling, so a UI thread can cancel through `cancel`) for the bridge page to deliver the code.
pub fn wait_for_code(p: &Pending, timeout: Duration, cancel: &dyn Fn() -> bool) -> anyhow::Result<String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cancel() {
            return Err(Fail::Cancelled.into());
        }
        match p.listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                match parse_callback_request(&raw) {
                    Ok((code, state)) if state == p.state => {
                        respond(&mut stream, "200 OK", OK_PAGE);
                        return Ok(code);
                    }
                    Ok(_) => respond(&mut stream, "400 Bad Request", "state mismatch"),
                    Err(_) if is_start_page(&raw) => redirect(&mut stream, &p.url),
                    Err(_) => respond(&mut stream, "404 Not Found", "not found"),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(e.into()),
        }
    }
    Err(Fail::TimedOut.into())
}

/// For the remote-only fallback: accepts the bare code, or the whole callback URL pasted/typed by the user.
pub fn code_from_user_input(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    if let Some((_, q)) = t.split_once('?') {
        for pair in q.split('&') {
            if let Some(("code", v)) = pair.split_once('=') {
                return Some(pct_decode(v));
            }
        }
        return None;
    }
    Some(t.to_string())
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: u64,
    #[serde(default)]
    scope: String,
}

fn into_tokens(r: TokenResponse, previous_refresh: &str) -> Tokens {
    Tokens {
        access_token: r.access_token,
        refresh_token: if r.refresh_token.is_empty() { previous_refresh.to_string() } else { r.refresh_token },
        expires_at: now_secs() + r.expires_in.max(60),
        scope: r.scope,
    }
}

fn post_token(a: &Agent, form: &[(&str, &str)]) -> anyhow::Result<TokenResponse> {
    let resp = match a.post(TOKEN_URL).send_form(form) {
        Ok(r) => r,
        Err(ureq::Error::Status(..)) => return Err(Fail::Refused.into()),
        Err(ureq::Error::Transport(_)) => return Err(Fail::Offline.into()),
    };
    Ok(serde_json::from_str(&resp.into_string()?)?)
}

/// Trades the authorization code for tokens.
pub fn exchange_code(a: &Agent, cfg: &AppConfig, p: &Pending, code: &str) -> anyhow::Result<Tokens> {
    let r = post_token(
        a,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &cfg.client_id),
            ("client_secret", &cfg.client_secret),
            ("redirect_uri", &cfg.redirect_uri),
            ("code_verifier", &p.verifier),
            ("code", code),
        ],
    )?;
    Ok(into_tokens(r, ""))
}

/// Same trade, for the remote-only fallback where the verifier was kept by the caller.
pub fn exchange_code_with_verifier(a: &Agent, cfg: &AppConfig, verifier: &str, code: &str) -> anyhow::Result<Tokens> {
    let r = post_token(
        a,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &cfg.client_id),
            ("client_secret", &cfg.client_secret),
            ("redirect_uri", &cfg.redirect_uri),
            ("code_verifier", verifier),
            ("code", code),
        ],
    )?;
    Ok(into_tokens(r, ""))
}

impl Pending {
    pub fn verifier(&self) -> &str {
        &self.verifier
    }
}

pub fn refresh(a: &Agent, cfg: &AppConfig, t: &Tokens) -> anyhow::Result<Tokens> {
    if t.refresh_token.is_empty() {
        return Err(Fail::Expired.into());
    }
    let r = post_token(
        a,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &cfg.client_id),
            ("client_secret", &cfg.client_secret),
            ("refresh_token", &t.refresh_token),
        ],
    )?;
    Ok(into_tokens(r, &t.refresh_token))
}

/// The saved sign-in, renewed first when it is about to expire (and saved again), so a caller just uses it.
pub fn fresh_tokens(a: &Agent, cfg: &AppConfig, dir: &Path) -> anyhow::Result<Tokens> {
    let t = Tokens::load(dir).ok_or(Fail::NotSignedIn)?;
    if !t.needs_refresh() {
        return Ok(t);
    }
    let renewed = refresh(a, cfg, &t)?;
    renewed.save(dir)?;
    Ok(renewed)
}

/// Sends a chat line as the signed-in user, renewing the token when Kick says it expired.
pub fn say(a: &Agent, cfg: &AppConfig, dir: &Path, broadcaster_user_id: u64, text: &str, reply_to: Option<&str>) -> anyhow::Result<()> {
    // A renewal Kick turns down means the saved sign-in is dead: that is "expired" to the person.
    let dead = |e: anyhow::Error| if Fail::of(&e) == Some(Fail::Refused) { Fail::Expired.into() } else { e };
    let t = fresh_tokens(a, cfg, dir).map_err(dead)?;
    match send_chat(a, &t.access_token, broadcaster_user_id, text, reply_to) {
        Err(e) if Fail::of(&e) == Some(Fail::Expired) => {
            let renewed = refresh(a, cfg, &t).map_err(dead)?;
            renewed.save(dir)?;
            send_chat(a, &renewed.access_token, broadcaster_user_id, text, reply_to)
        }
        r => r,
    }
}

/// Reads `(user_id, name)` out of the answer of `GET /public/v1/users` (the signed-in user when no id is given).
pub fn parse_user(json: &str) -> Option<(u64, String)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let u = v.get("data")?.as_array()?.first()?;
    let name = u.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    Some((u.get("user_id")?.as_u64()?, name.to_string()))
}

/// The signed-in user's id and name. Needs the `user:read` scope.
pub fn fetch_user(a: &Agent, access_token: &str) -> anyhow::Result<(u64, String)> {
    let resp = a
        .get(USERS_URL)
        .set("Authorization", &format!("Bearer {access_token}"))
        .call()
        .map_err(crate::http::sanitize_error)?;
    parse_user(&resp.into_string()?).ok_or_else(|| anyhow::anyhow!("unexpected answer from Kick (users)"))
}

/// Body of `POST /public/v1/chat` for a message sent as the signed-in user.
pub fn chat_body(broadcaster_user_id: u64, content: &str, reply_to: Option<&str>) -> anyhow::Result<String> {
    let content = content.trim();
    anyhow::ensure!(!content.is_empty(), "empty message");
    let content: String = content.chars().take(MAX_CHAT_CHARS).collect();
    let mut body = serde_json::json!({
        "broadcaster_user_id": broadcaster_user_id,
        "content": content,
        "type": "user",
    });
    // A reply names the message it answers (its id comes with every message of the chat).
    if let Some(id) = reply_to.filter(|id| !id.is_empty()) {
        body["reply_to_message_id"] = serde_json::Value::String(id.to_string());
    }
    Ok(body.to_string())
}

/// Sends a chat message as the signed-in user. Needs the `chat:write` scope.
pub fn send_chat(a: &Agent, access_token: &str, broadcaster_user_id: u64, content: &str, reply_to: Option<&str>) -> anyhow::Result<()> {
    let body = chat_body(broadcaster_user_id, content, reply_to)?;
    match a
        .post(CHAT_URL)
        .set("Authorization", &format!("Bearer {access_token}"))
        .set("Content-Type", "application/json")
        .send_string(&body)
    {
        Ok(r) => {
            // {"data":{"is_sent":true,"message_id":"..."}}: a line Kick says it did not send is not a success.
            let said = r.into_string().unwrap_or_default();
            let sent = serde_json::from_str::<serde_json::Value>(&said).ok().and_then(|v| v.pointer("/data/is_sent").and_then(|b| b.as_bool()));
            if sent == Some(false) {
                return Err(Fail::Rejected.into());
            }
            Ok(())
        }
        Err(ureq::Error::Status(code, r)) => Err(Fail::from_chat_status(code, &r.into_string().unwrap_or_default()).into()),
        Err(ureq::Error::Transport(_)) => Err(Fail::Offline.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc7636_example() {
        // RFC 7636, appendix B.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn percent_round_trip() {
        let s = "user:read channel:read chat:write?&=/ü";
        assert_eq!(pct_decode(&pct_encode(s)), s);
        assert_eq!(pct_encode("a b"), "a%20b");
        assert_eq!(pct_decode("a+b%2Fc"), "a b/c");
        assert_eq!(pct_decode("100%"), "100%");
    }

    #[test]
    fn callback_request_is_parsed() {
        let raw = "GET /callback?code=abc%2Fdef&state=n0nce.MTkyLjE2OC4xLjU6ODA4MA HTTP/1.1\r\nHost: x\r\n\r\n";
        let (c, s) = parse_callback_request(raw).unwrap();
        assert_eq!(c, "abc/def");
        assert_eq!(s, "n0nce.MTkyLjE2OC4xLjU6ODA4MA");
        assert!(parse_callback_request("GET /other?code=1&state=2 HTTP/1.1").is_err());
        assert!(parse_callback_request("POST /callback?code=1&state=2 HTTP/1.1").is_err());
        assert!(parse_callback_request("GET /callback?state=2 HTTP/1.1").is_err());
    }

    #[test]
    fn user_input_accepts_code_or_url() {
        assert_eq!(code_from_user_input("  abc123 ").as_deref(), Some("abc123"));
        assert_eq!(
            code_from_user_input("https://x.github.io/callback.html?code=zz%2B1&state=q").as_deref(),
            Some("zz+1")
        );
        assert_eq!(code_from_user_input("https://x/callback.html?state=q"), None);
        assert_eq!(code_from_user_input("   "), None);
    }

    #[test]
    fn user_answer_is_parsed() {
        let ok = r#"{"data":[{"email":"a@b.c","name":"Klyntara","profile_picture":"x","user_id":123}],"message":"OK"}"#;
        assert_eq!(parse_user(ok), Some((123, "Klyntara".to_string())));
        assert_eq!(parse_user(r#"{"data":[],"message":"OK"}"#), None);
        assert_eq!(parse_user("not json"), None);
    }

    #[test]
    fn chat_answers_map_to_friendly_failures() {
        assert_eq!(Fail::from_chat_status(401, ""), Fail::Expired);
        assert_eq!(Fail::from_chat_status(403, ""), Fail::NotAllowed);
        assert_eq!(Fail::from_chat_status(429, ""), Fail::TooFast);
        assert_eq!(Fail::from_chat_status(400, r#"{"data":"MAX_SPECIAL_CHARS_ERROR","message":"Bad Request"}"#), Fail::SpecialChars);
        assert_eq!(Fail::from_chat_status(400, "other"), Fail::Rejected);
        assert_eq!(Fail::from_chat_status(500, ""), Fail::Rejected);
    }

    #[test]
    fn failures_are_found_through_context() {
        let e = anyhow::Error::new(Fail::Offline).context("while renewing");
        assert_eq!(Fail::of(&e), Some(Fail::Offline));
        assert_eq!(Fail::of(&anyhow::anyhow!("plain")), None);
        // a missing Kick app file is NoApp, with the detail kept for the log
        let missing = AppConfig::load(std::path::Path::new("/definitely/not/here")).unwrap_err();
        assert_eq!(Fail::of(&missing), Some(Fail::NoApp));
        assert!(format!("{missing:#}").contains("kick-app.json"));
    }

    #[test]
    fn chat_body_is_trimmed_and_capped() {
        let b: serde_json::Value = serde_json::from_str(&chat_body(42, "  hola  ", None).unwrap()).unwrap();
        assert_eq!(b["broadcaster_user_id"], 42);
        assert_eq!(b["content"], "hola");
        assert_eq!(b["type"], "user");
        let long = "x".repeat(900);
        let b: serde_json::Value = serde_json::from_str(&chat_body(1, &long, None).unwrap()).unwrap();
        assert_eq!(b["content"].as_str().unwrap().chars().count(), MAX_CHAT_CHARS);
        assert!(chat_body(1, "   ", None).is_err());
        // a reply carries the id of the message it answers
        let r: serde_json::Value = serde_json::from_str(&chat_body(7, "yes", Some("msg-123")).unwrap()).unwrap();
        assert_eq!(r["reply_to_message_id"], "msg-123");
        assert_eq!(r["content"], "yes");
        let plain: serde_json::Value = serde_json::from_str(&chat_body(7, "yes", Some("")).unwrap()).unwrap();
        assert!(plain.get("reply_to_message_id").is_none());
    }

    #[test]
    fn tokens_refresh_logic_and_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("ok-auth-test-{}", std::process::id()));
        let fresh = Tokens { access_token: "a".into(), refresh_token: "r".into(), expires_at: now_secs() + 3600, scope: String::new() };
        let stale = Tokens { expires_at: now_secs() + 10, ..fresh.clone() };
        assert!(!fresh.needs_refresh());
        assert!(stale.needs_refresh());
        fresh.save(&dir).unwrap();
        let back = Tokens::load(&dir).unwrap();
        assert_eq!(back.refresh_token, "r");
        Tokens::clear(&dir);
        assert!(Tokens::load(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_local_round_trip_through_the_listener() {
        let cfg = AppConfig {
            client_id: "id".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://example.github.io/callback.html".into(),
        };
        let p = begin(&cfg).unwrap();
        assert!(p.url.starts_with(AUTHORIZE_URL));
        assert!(p.url.contains("code_challenge_method=S256"));
        assert!(!p.url.contains("secret"));
        // Same machine: send the request the bridge page would send.
        let state = p.state.clone();
        let addr = p.listener.local_addr().unwrap();
        assert!(p.local_url().starts_with("http://"));
        let url = p.url.clone();
        let h = std::thread::spawn(move || {
            let ask = |req: String| {
                let mut s = std::net::TcpStream::connect(addr).unwrap();
                write!(s, "{req}").unwrap();
                let mut out = String::new();
                let _ = s.read_to_string(&mut out);
                out
            };
            // a phone that cannot scan the QR code opens the TV's address: it is sent on to Kick, same address as the QR
            let page = ask("GET / HTTP/1.1\r\nHost: tv\r\n\r\n".to_string());
            assert!(page.starts_with("HTTP/1.1 302"), "{page}");
            assert!(page.contains(&format!("Location: {url}\r\n")));
            let unknown = ask("GET /favicon.ico HTTP/1.1\r\nHost: tv\r\n\r\n".to_string());
            assert!(unknown.starts_with("HTTP/1.1 404"));
            ask(format!("GET /callback?code=THECODE&state={} HTTP/1.1\r\nHost: tv\r\n\r\n", pct_encode(&state)))
        });
        let code = wait_for_code(&p, Duration::from_secs(5), &|| false).unwrap();
        assert_eq!(code, "THECODE");
        assert!(h.join().unwrap().starts_with("HTTP/1.1 200"));
    }
}
