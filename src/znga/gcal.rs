//! Google Calendar (specs/znga-calendar.md): signing in with the person's
//! own OAuth client (REQ-ZCAL-001) and creating events that invite people
//! (REQ-ZCAL-004). Blocking calls: run them on a thread of their own.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use sha2::Digest as _;

const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const EVENTS: &str = "https://www.googleapis.com/calendar/v3/calendars/primary/events";
pub const SCOPES: &str = "openid email https://www.googleapis.com/auth/calendar.events";
/// Keychain names (REQ-ZCAL-001.A3).
pub const REFRESH_SECRET: &str = "google-calendar-refresh";
pub const CLIENT_SECRET: &str = "google-calendar-client-secret";
/// How long the browser sign-in may take.
const SIGN_IN_WAIT: Duration = Duration::from_secs(300);

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random_text(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).expect("the system has randomness");
    b64url(&buffer)
}

/// A PKCE pair: the verifier kept here, the S256 challenge sent.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

impl Pkce {
    pub fn new() -> Self {
        Self::from_verifier(random_text(48))
    }

    pub fn from_verifier(verifier: String) -> Self {
        let challenge = b64url(&sha2::Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }
}

/// `application/x-www-form-urlencoded` and query escaping.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(value) => {
                        out.push(value);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", escape(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Google's sign-in page for this client (REQ-ZCAL-001.A1).
pub fn auth_url(client_id: &str, redirect: &str, challenge: &str, state: &str) -> String {
    format!(
        "{AUTH}?{}",
        form(&[
            ("client_id", client_id.trim()),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ])
    )
}

/// The code in the browser's redirect, `GET /?state=…&code=… HTTP/1.1`,
/// when its state is the one sent (REQ-ZCAL-001.A2).
pub fn redirect_code(request_line: &str, state: &str) -> Result<String, String> {
    let target = request_line.split_whitespace().nth(1).unwrap_or_default();
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let mut code = None;
    let mut got_state = None;
    let mut error = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "code" => code = Some(unescape(value)),
            "state" => got_state = Some(unescape(value)),
            "error" => error = Some(unescape(value)),
            _ => {}
        }
    }
    if let Some(error) = error {
        return Err(if error == "access_denied" {
            "Google sign-in was cancelled.".into()
        } else {
            format!("Google refused the sign-in: {error}")
        });
    }
    if got_state.as_deref() != Some(state) {
        return Err("The sign-in answer did not match this request, so it was ignored.".into());
    }
    code.filter(|code| !code.is_empty())
        .ok_or_else(|| "Google's answer had no sign-in code.".into())
}

/// The email address in an OpenID `id_token` (display only; Google sent it
/// over TLS to this program).
pub fn email_in_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value["email"].as_str().map(str::to_owned)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .proxy(crate::proxy::ureq_proxy())
        .build()
        .into()
}

fn google_error(status: u16, body: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let message = value["error"]["message"]
        .as_str()
        .or_else(|| value["error_description"].as_str())
        .or_else(|| value["error"].as_str())
        .unwrap_or("it returned an error");
    format!("Google answered with HTTP {status}: {message}")
}

fn post_form(url: &str, body: &str) -> Result<serde_json::Value, String> {
    let mut response = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .send(body)
        .map_err(|e| format!("Could not reach Google ({e})."))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|_| "Google's answer could not be read.".to_owned())?;
    if !(200..300).contains(&status) {
        return Err(google_error(status, &text));
    }
    serde_json::from_str(&text).map_err(|_| "Google's answer could not be read.".into())
}

/// Where connecting stands, as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Connect {
    #[default]
    Idle,
    /// Waiting for the browser sign-in.
    Waiting,
    Failed(String),
    /// Connected as this email address.
    Done(String),
}

static CONNECT: Mutex<Connect> = Mutex::new(Connect::Idle);
static ACCESS: Mutex<Option<(String, Instant)>> = Mutex::new(None);

pub fn connect_state() -> Connect {
    CONNECT.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Takes a finished connection's result once, for the app to keep.
pub fn take_finished() -> Option<Connect> {
    let mut state = CONNECT.lock().unwrap_or_else(|p| p.into_inner());
    match &*state {
        Connect::Done(_) | Connect::Failed(_) => {
            let done = state.clone();
            if matches!(done, Connect::Done(_)) {
                *state = Connect::Idle;
            }
            Some(done)
        }
        _ => None,
    }
}

fn set(state: Connect) {
    *CONNECT.lock().unwrap_or_else(|p| p.into_inner()) = state;
}

/// Signs in through the browser and keeps the refresh token in the
/// keychain (REQ-ZCAL-001). `wake` redraws the window when it is done.
pub fn connect(client_id: String, client_secret: String, wake: impl Fn() + Send + 'static) {
    if connect_state() == Connect::Waiting {
        return;
    }
    set(Connect::Waiting);
    std::thread::Builder::new()
        .name("znga-google-sign-in".into())
        .spawn(move || {
            let result = sign_in(&client_id, &client_secret);
            set(match result {
                Ok(email) => Connect::Done(email),
                Err(error) => Connect::Failed(error),
            });
            wake();
        })
        .ok();
}

fn sign_in(client_id: &str, client_secret: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Could not wait for Google's answer: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/");
    let pkce = Pkce::new();
    let state = random_text(16);
    let url = auth_url(client_id, &redirect, &pkce.challenge, &state);
    open::that_detached(&url).map_err(|e| format!("Could not open the browser: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if started.elapsed() > SIGN_IN_WAIT {
                    return Err("Google sign-in took too long. Click Connect again.".into());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(error) => return Err(format!("Google's answer could not be read: {error}")),
        }
    };
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut buffer = [0u8; 8192];
    let read = stream.read(&mut buffer).unwrap_or(0);
    let request = String::from_utf8_lossy(&buffer[..read]);
    let first = request.lines().next().unwrap_or_default();
    let code = redirect_code(first, &state);
    let page = match &code {
        Ok(_) => "SuperWhatsapp is connected to Google Calendar. You can close this tab.",
        Err(error) => error.as_str(),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\nconnection: close\r\n\r\n\
         <!doctype html><meta charset=utf-8><title>SuperWhatsapp</title>\
         <body style=\"font-family:system-ui;padding:3em\"><p>{}</p></body>",
        page.replace('<', "&lt;")
    );
    let code = code?;
    let answer = post_form(
        TOKEN,
        &form(&[
            ("code", &code),
            ("client_id", client_id.trim()),
            ("client_secret", client_secret.trim()),
            ("redirect_uri", &redirect),
            ("grant_type", "authorization_code"),
            ("code_verifier", &pkce.verifier),
        ]),
    )?;
    let refresh = answer["refresh_token"]
        .as_str()
        .ok_or("Google gave no lasting sign-in. Disconnect and connect again.")?;
    super::keys::store_secret(REFRESH_SECRET, refresh)?;
    super::keys::store_secret(CLIENT_SECRET, client_secret.trim())?;
    keep_access(&answer);
    Ok(answer["id_token"]
        .as_str()
        .and_then(email_in_id_token)
        .unwrap_or_else(|| "your Google account".into()))
}

fn keep_access(answer: &serde_json::Value) {
    if let Some(token) = answer["access_token"].as_str() {
        let seconds = answer["expires_in"]
            .as_u64()
            .unwrap_or(3600)
            .saturating_sub(60);
        *ACCESS.lock().unwrap_or_else(|p| p.into_inner()) = Some((
            token.to_owned(),
            Instant::now() + Duration::from_secs(seconds),
        ));
    }
}

/// Whether a lasting sign-in is saved.
pub fn connected() -> bool {
    super::keys::secret(REFRESH_SECRET).is_some()
}

/// Forgets the sign-in (REQ-ZCAL-001.A3).
pub fn disconnect() {
    super::keys::forget_secret(REFRESH_SECRET);
    super::keys::forget_secret(CLIENT_SECRET);
    *ACCESS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    set(Connect::Idle);
}

/// A current access token, renewed when it ran out (REQ-ZCAL-001.A4).
pub fn access_token(client_id: &str) -> Result<String, String> {
    if let Some((token, until)) = ACCESS.lock().unwrap_or_else(|p| p.into_inner()).clone()
        && until > Instant::now()
    {
        return Ok(token);
    }
    let refresh = super::keys::secret(REFRESH_SECRET)
        .ok_or("Google Calendar is not connected. Connect it in Settings › Znga.")?;
    let client_secret = super::keys::secret(CLIENT_SECRET).unwrap_or_default();
    let answer = post_form(
        TOKEN,
        &form(&[
            ("client_id", client_id.trim()),
            ("client_secret", &client_secret),
            ("refresh_token", &refresh),
            ("grant_type", "refresh_token"),
        ]),
    )
    .map_err(|error| format!("{error}. Connect Google Calendar again in Settings › Znga."))?;
    keep_access(&answer);
    answer["access_token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "Google gave no access. Connect it again in Settings › Znga.".into())
}

/// One guest of an event.
#[derive(Clone, Debug, PartialEq)]
pub struct Attendee {
    pub name: String,
    pub email: String,
}

/// RFC 3339 local time with its offset, in `zone`.
fn rfc3339(seconds: i64, zone: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|t| {
            t.to_zoned(zone.clone())
                .strftime("%Y-%m-%dT%H:%M:%S%:z")
                .to_string()
        })
        .unwrap_or_default()
}

/// The Calendar API event (REQ-ZCAL-004.A1).
pub fn event_body(
    event: &super::calendar::Event,
    attendees: &[Attendee],
    zone: &jiff::tz::TimeZone,
) -> serde_json::Value {
    let zone_name = zone.iana_name().unwrap_or("UTC");
    let mut body = serde_json::json!({
        "summary": event.title,
        "start": {"dateTime": rfc3339(event.start, zone), "timeZone": zone_name},
        "end": {"dateTime": rfc3339(event.end, zone), "timeZone": zone_name},
        "attendees": attendees
            .iter()
            .map(|a| {
                if a.name.is_empty() {
                    serde_json::json!({"email": a.email})
                } else {
                    serde_json::json!({"email": a.email, "displayName": a.name})
                }
            })
            .collect::<Vec<_>>(),
    });
    if !event.place.is_empty() {
        body["location"] = event.place.clone().into();
    }
    if !event.notes.is_empty() {
        body["description"] = event.notes.clone().into();
    }
    body
}

pub fn insert_url() -> String {
    format!("{EVENTS}?sendUpdates=all")
}

/// Creates the event and has Google email the guests (REQ-ZCAL-004).
/// Returns the event's link.
pub fn insert_event(client_id: &str, body: &serde_json::Value) -> Result<String, String> {
    let token = access_token(client_id)?;
    let mut response = agent()
        .post(&insert_url())
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send(body.to_string().as_bytes())
        .map_err(|e| format!("Could not reach Google Calendar ({e})."))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|_| "Google Calendar's answer could not be read.".to_owned())?;
    if !(200..300).contains(&status) {
        if status == 401 {
            *ACCESS.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        return Err(google_error(status, &text));
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    Ok(value["htmlLink"].as_str().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_link_asks_for_calendar_events_with_pkce() {
        let pkce = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
        // RFC 7636's example.
        assert_eq!(
            pkce.challenge,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let url = auth_url(
            "id.apps.googleusercontent.com",
            "http://127.0.0.1:5000/",
            &pkce.challenge,
            "s1",
        );
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(url.contains(
            "scope=openid%20email%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcalendar.events"
        ));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2F"));
        assert!(url.contains("state=s1"));
        assert!(url.contains("access_type=offline"));
    }

    #[test]
    fn only_the_redirect_with_our_state_is_taken() {
        assert_eq!(
            redirect_code("GET /?state=s1&code=4%2F0Ab&scope=x HTTP/1.1", "s1").unwrap(),
            "4/0Ab"
        );
        assert!(redirect_code("GET /?state=other&code=abc HTTP/1.1", "s1").is_err());
        assert!(
            redirect_code("GET /?error=access_denied&state=s1 HTTP/1.1", "s1")
                .unwrap_err()
                .contains("cancelled")
        );
    }

    #[test]
    fn the_event_invites_the_guests_in_this_time_zone() {
        let zone = jiff::tz::TimeZone::get("Asia/Kolkata").unwrap();
        let start = jiff::civil::date(2026, 12, 5)
            .at(17, 0, 0, 0)
            .to_zoned(zone.clone())
            .unwrap()
            .timestamp()
            .as_second();
        let event = super::super::calendar::Event {
            title: "Coffee with Ada".into(),
            start,
            end: start + 3600,
            place: "Harbour House".into(),
            notes: "From your chat with Ada".into(),
        };
        let body = event_body(
            &event,
            &[Attendee {
                name: "Ada".into(),
                email: "ada@example.com".into(),
            }],
            &zone,
        );
        assert_eq!(body["summary"], "Coffee with Ada");
        assert_eq!(body["start"]["dateTime"], "2026-12-05T17:00:00+05:30");
        assert_eq!(body["end"]["dateTime"], "2026-12-05T18:00:00+05:30");
        assert_eq!(body["start"]["timeZone"], "Asia/Kolkata");
        assert_eq!(body["location"], "Harbour House");
        assert_eq!(body["description"], "From your chat with Ada");
        assert_eq!(body["attendees"][0]["email"], "ada@example.com");
        assert_eq!(body["attendees"].as_array().unwrap().len(), 1);
        assert!(insert_url().ends_with("?sendUpdates=all"));
    }

    #[test]
    fn the_email_comes_from_the_id_token() {
        let payload = b64url(br#"{"email":"me@example.com","sub":"1"}"#);
        assert_eq!(
            email_in_id_token(&format!("h.{payload}.sig")).as_deref(),
            Some("me@example.com")
        );
    }

    #[test]
    fn the_refresh_token_lives_in_the_keychain_and_disconnect_forgets_it() {
        super::super::keys::store_secret(REFRESH_SECRET, "1//r").unwrap();
        assert!(connected());
        disconnect();
        assert!(!connected());
    }
}
