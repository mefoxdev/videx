//! The ViDE account: signing in with Telegram, no passwords.
//!
//! The account lives on the ViDE site (vide.mefox.dev, vide-site's auth.go);
//! it is made the first time someone signs in with Telegram and is bound to
//! their Telegram user id. videx signs in as a native app (RFC 8252):
//!
//! 1. listen on 127.0.0.1 (a free port), make a PKCE verifier and a state;
//! 2. open the browser at `<server>/login?port&state&challenge`: the site
//!    sends the person to Telegram (OpenID Connect) and back;
//! 3. the site sends the browser to `http://127.0.0.1:<port>/callback` with
//!    a one-time code; videx trades it, with the verifier, for a session token
//!    at `POST /api/auth/token`.
//!
//! The token and the account are kept in `<config>/videx/account.json`
//! (0600). `VIDEX_ACCOUNT_SERVER` points at another site (a test one).

use crate::config;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const DEFAULT_SERVER: &str = "https://vide.mefox.dev";
/// How long the browser has to come back.
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Telegram {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub picture: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub telegram: Telegram,
}

impl Account {
    /// "Fox (@fox)", or what there is of it.
    pub fn label(&self) -> String {
        let name = if self.name.is_empty() {
            &self.telegram.name
        } else {
            &self.name
        };
        match (name.is_empty(), self.telegram.username.is_empty()) {
            (false, false) => format!("{name} (@{})", self.telegram.username),
            (false, true) => name.clone(),
            (true, false) => format!("@{}", self.telegram.username),
            (true, true) => self.id.clone(),
        }
    }
}

/// What account.json holds.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Saved {
    pub server: String,
    pub token: String,
    pub account: Account,
}

pub fn path() -> PathBuf {
    config::config_dir().join("account.json")
}

pub fn server() -> String {
    std::env::var("VIDEX_ACCOUNT_SERVER")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.into())
}

/// The signed-in account, if there is one for this server.
pub fn load() -> Option<Saved> {
    let s: Saved = serde_json::from_slice(&std::fs::read(path()).ok()?).ok()?;
    (!s.token.is_empty() && s.server == server()).then_some(s)
}

fn save(s: &Saved) -> Result<(), String> {
    let dir = config::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    config::write_private(&path(), &data).map_err(|e| format!("{}: {e}", path().display()))
}

fn forget() {
    let _ = std::fs::remove_file(path());
}

fn random(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| format!("no randomness: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

fn s256(v: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()))
}

fn agent() -> ureq::Agent {
    crate::llm::http_agent(Duration::from_secs(30))
}

/// Opens a URL in the person's browser.
pub fn open_browser(url: &str) -> Result<(), String> {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    r.map(|_| ())
        .map_err(|e| format!("the browser could not be opened: {e}"))
}

/// Signs in with Telegram. `open` is given the URL to show in a browser (it
/// should open it, and may print it); `cancel` stops the wait.
pub fn login(open: impl FnOnce(&str), cancel: &Arc<AtomicBool>) -> Result<Saved, String> {
    let server = server();
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("could not listen on 127.0.0.1: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let verifier = random(32)?;
    let state = random(24)?;
    let url = format!(
        "{server}/login?port={port}&state={state}&challenge={}&challenge_method=S256",
        s256(&verifier)
    );
    open(&url);

    let end = Instant::now() + LOGIN_WAIT;
    let code = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("signing in was cancelled".into());
        }
        if Instant::now() > end {
            return Err("the browser did not come back in 10 minutes: try again".into());
        }
        match listener.accept() {
            Ok((stream, _)) => match callback(stream, &state) {
                Some(r) => break r?,
                None => continue, // not ours (a favicon, a stray request)
            },
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    drop(listener);

    redeem(
        &server,
        serde_json::json!({"code": code, "verifier": verifier}),
    )
    .map_err(|(_, m)| m)
}

/// Trades a code (or, for a QR code, the state) and the verifier for a
/// session and saves it. Err((the server's error code, a message)).
fn redeem(server: &str, body: serde_json::Value) -> Result<Saved, (String, String)> {
    let mut resp = agent()
        .post(&format!("{server}/api/auth/token"))
        .header("Content-Type", "application/json")
        .send(body.to_string().as_bytes())
        .map_err(|e| (String::new(), format!("{server} could not be reached: {e}")))?;
    let status = resp.status().as_u16();
    let v: serde_json::Value = serde_json::from_reader(resp.body_mut().as_reader().take(64 << 10))
        .map_err(|e| {
            (
                String::new(),
                format!("{server} sent a bad answer ({status}): {e}"),
            )
        })?;
    if status != 200 {
        return Err((
            v["error"].as_str().unwrap_or("").to_string(),
            api_message(&v, status),
        ));
    }
    let saved = Saved {
        server: server.to_string(),
        token: v["token"].as_str().unwrap_or("").into(),
        account: serde_json::from_value(v["account"].clone())
            .map_err(|e| (String::new(), format!("the account in the answer: {e}")))?,
    };
    if saved.token.is_empty() {
        return Err((String::new(), "the server sent no token".into()));
    }
    save(&saved).map_err(|e| (String::new(), e))?;
    Ok(saved)
}

/// Signing in on a phone: a QR code with the sign-in address. The site keeps
/// the result, and videx asks for it with the state and the verifier (the
/// verifier never leaves videx). A QR code is good for 10 minutes; show a
/// new one after `expired`.
#[derive(Debug)]
pub struct QrLogin {
    pub url: String,
    server: String,
    state: String,
    verifier: String,
    started: Instant,
}

/// How often to ask the site whether the phone has signed in.
pub const QR_POLL: Duration = Duration::from_secs(2);

impl QrLogin {
    pub fn new() -> Result<QrLogin, String> {
        let server = server();
        let verifier = random(32)?;
        let state = random(24)?;
        Ok(QrLogin {
            url: format!(
                "{server}/login?mode=qr&state={state}&challenge={}&challenge_method=S256",
                s256(&verifier)
            ),
            server,
            state,
            verifier,
            started: Instant::now(),
        })
    }

    /// A little less than the site keeps it.
    pub fn expired(&self) -> bool {
        self.started.elapsed() > LOGIN_WAIT - Duration::from_secs(30)
    }

    /// Ok(None): the phone has not signed in yet (or the code was not
    /// opened yet); Ok(Some): signed in and saved.
    pub fn poll(&self) -> Result<Option<Saved>, String> {
        match redeem(
            &self.server,
            serde_json::json!({"state": self.state, "verifier": self.verifier}),
        ) {
            Ok(s) => Ok(Some(s)),
            // not opened yet (the site has not heard of it) or not finished
            Err((e, _)) if e == "authorization_pending" || e == "invalid_grant" => Ok(None),
            Err((e, _)) if e == "access_denied" || e == "denied" => {
                Err("signing in was cancelled on Telegram's page".into())
            }
            Err((_, m)) => Err(m),
        }
    }
}

fn api_message(v: &serde_json::Value, status: u16) -> String {
    v["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("the server answered {status}"))
}

/// Reads one request on the loopback port. None: not the callback (or not
/// ours); Some(Ok(code)) or Some(Err(why)) otherwise. Answers the browser.
fn callback(mut stream: TcpStream, state: &str) -> Option<Result<String, String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    reader.by_ref().take(8192).read_line(&mut line).ok()?;
    // the headers are not needed; read them so the browser is not reset
    let mut h = String::new();
    while reader.by_ref().take(8192).read_line(&mut h).ok()? > 2 {
        h.clear();
    }
    let target = line.split_whitespace().nth(1).unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if !line.starts_with("GET ") || path != "/callback" {
        respond(&mut stream, 404, "Not found", "");
        return None;
    }
    let q: std::collections::HashMap<String, String> = query
        .split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((unescape(k), unescape(v)))
        })
        .collect();
    if q.get("state").map(String::as_str) != Some(state) {
        respond(
            &mut stream,
            400,
            "This sign-in is not from this videx",
            "Start signing in again from videx.",
        );
        return None;
    }
    if let Some(code) = q.get("code").filter(|c| !c.is_empty()) {
        respond(
            &mut stream,
            200,
            "Signed in",
            "You can close this tab and go back to videx.",
        );
        return Some(Ok(code.clone()));
    }
    let why = match q.get("error").map(String::as_str).unwrap_or("") {
        "access_denied" | "denied" => "you cancelled signing in on Telegram's page".to_string(),
        "telegram_failed" => "Telegram did not confirm who you are: try again".to_string(),
        "" => "the server sent no code".to_string(),
        e => format!("the server said: {e}"),
    };
    respond(
        &mut stream,
        200,
        "Not signed in",
        &format!("{}.", capitalize(&why)),
    );
    Some(Err(why))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn respond(stream: &mut TcpStream, status: u16, title: &str, text: &str) {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{t} · videx</title>\
<style>body{{margin:0;background:#09090b;color:#d4d4d8;font:16px/1.6 system-ui,sans-serif}}\
main{{max-width:520px;margin:15vh auto;padding:0 24px}}h1{{color:#fafafa;font-size:24px;font-weight:600}}p{{color:#a1a1aa}}</style>\
</head><body><main><h1>{t}</h1><p>{x}</p></main></body></html>",
        t = esc(title),
        x = esc(text)
    );
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Asks the server who the saved token belongs to and keeps the answer.
/// Err("signed out") when the server has ended the session.
pub fn refresh(s: &Saved) -> Result<Saved, String> {
    let mut resp = agent()
        .get(&format!("{}/api/me", s.server))
        .header("Authorization", &format!("Bearer {}", s.token))
        .call()
        .map_err(|e| format!("{} could not be reached: {e}", s.server))?;
    let status = resp.status().as_u16();
    let v: serde_json::Value =
        serde_json::from_reader(resp.body_mut().as_reader().take(64 << 10)).unwrap_or_default();
    if status == 401 {
        forget();
        return Err(SIGNED_OUT.into());
    }
    if status != 200 {
        return Err(api_message(&v, status));
    }
    let mut out = s.clone();
    out.account = serde_json::from_value(v).map_err(|e| format!("the account: {e}"))?;
    if out.account != s.account {
        save(&out)?;
    }
    Ok(out)
}

pub const SIGNED_OUT: &str = "the session has ended: sign in again";

/// Signs out: the server ends the session, the saved token is removed (even
/// when the server cannot be reached).
pub fn logout() -> Result<(), String> {
    let Some(s) = load() else {
        forget();
        return Ok(());
    };
    forget();
    let resp = agent()
        .post(&format!("{}/api/logout", s.server))
        .header("Authorization", &format!("Bearer {}", s.token))
        .send(&[][..])
        .map_err(|e| format!("signed out here, but {} could not be told: {e}", s.server))?;
    match resp.status().as_u16() {
        204 | 200 | 401 => Ok(()),
        c => Err(format!("signed out here, but {} answered {c}", s.server)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_rfc7636() {
        // base64url(sha256), no padding (checked with Python's hashlib)
        assert_eq!(
            s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW-gFjJWT9rM"),
            "mHAsm07dYm6DDWeiR3TGptoGR4xivZOeMdm_5uKEXnQ"
        );
        let v = random(32).unwrap();
        assert_eq!(v.len(), 43);
        assert_ne!(v, random(32).unwrap());
    }

    #[test]
    fn unescapes_queries() {
        assert_eq!(unescape("a%2Fb+c%"), "a/b c%");
        assert_eq!(unescape("%zz"), "%zz");
        assert_eq!(unescape("x%41"), "xA");
    }

    #[test]
    fn labels() {
        let mut a = Account {
            id: "vabc".into(),
            ..Default::default()
        };
        assert_eq!(a.label(), "vabc");
        a.telegram.username = "fox".into();
        assert_eq!(a.label(), "@fox");
        a.name = "Fox".into();
        assert_eq!(a.label(), "Fox (@fox)");
    }

    /// The loopback side: the browser comes back with the right state and a
    /// code; a wrong state and stray requests are ignored.
    #[test]
    fn callback_takes_only_its_state() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let send = move |req: &'static str| {
            std::thread::spawn(move || {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                s.write_all(req.as_bytes()).unwrap();
                let mut out = String::new();
                let _ = s.read_to_string(&mut out);
                out
            })
        };
        let cases: [(&str, Option<Result<String, String>>, &str); 4] = [
            ("GET /favicon.ico HTTP/1.1\r\nHost: x\r\n\r\n", None, "404"),
            (
                "GET /callback?code=c&state=other HTTP/1.1\r\n\r\n",
                None,
                "400",
            ),
            (
                "GET /callback?error=access_denied&state=st HTTP/1.1\r\n\r\n",
                Some(Err("you cancelled signing in on Telegram's page".into())),
                "Not signed in",
            ),
            (
                "GET /callback?code=c%2Bd&state=st HTTP/1.1\r\nHost: x\r\n\r\n",
                Some(Ok("c+d".into())),
                "Signed in",
            ),
        ];
        for (req, want, page) in cases {
            let t = send(req);
            let (stream, _) = l.accept().unwrap();
            assert_eq!(callback(stream, "st"), want, "{req}");
            assert!(t.join().unwrap().contains(page), "{req}");
        }
    }

    /// The QR sign-in against a running vide-site whose Telegram agrees at
    /// once (a test server): VIDEX_E2E=1 VIDEX_ACCOUNT_SERVER=… with
    /// XDG_CONFIG_HOME pointing at a scratch folder.
    #[test]
    #[ignore]
    fn qr_sign_in_e2e() {
        if std::env::var("VIDEX_E2E").is_err() {
            return;
        }
        let qr = QrLogin::new().unwrap();
        assert!(qr.poll().unwrap().is_none(), "nothing before the phone");
        // the phone: the confirm page, then its link through Telegram
        let mut r = agent().get(&qr.url).call().unwrap();
        let page = r.body_mut().read_to_string().unwrap();
        assert!(page.contains("your own screen"), "{page}");
        let href = page
            .split("href=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let href = href.replace("&amp;", "&").replace("&#43;", "+");
        let mut r = agent().get(&href).call().unwrap();
        let done = r.body_mut().read_to_string().unwrap();
        assert!(done.contains("Signed in"), "{done}");
        let s = qr.poll().unwrap().expect("signed in after the phone");
        assert!(s.token.starts_with("vt_"));
        assert_eq!(load().unwrap().token, s.token);
    }
}
