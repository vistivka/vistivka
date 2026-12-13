//! AI programs may ask for access themselves instead of being given the key:
//! OAuth 2.1 with PKCE, as MCP describes it. Vistivka is both the authorization
//! server and the resource, on 127.0.0.1. The program opens the browser at
//! /authorize, the user says yes or no in Vistivka's own window (a web page
//! cannot click it), and the program gets a token. Programs let in are listed
//! in Settings → MCP server and can be cut off there.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::mcp::{self, Ask, Response};
use crate::AppState;

pub const STORE_KEY: &str = "mcp:oauth";
const CODE_TTL: i64 = 120_000;
const ACCESS_TTL: i64 = 24 * 3_600_000;
const REFRESH_TTL: i64 = 90 * 24 * 3_600_000;
/// How long the browser waits for the user's answer.
const APPROVE_WAIT: Duration = Duration::from_secs(120);
const MAX_CLIENTS: usize = 50;

#[derive(Default)]
pub struct Auth {
    /// Read from the secrets on first use.
    data: Mutex<Option<Data>>,
    codes: Mutex<HashMap<String, Code>>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Data {
    clients: Vec<Client>,
    grants: Vec<Grant>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Client {
    id: String,
    name: String,
    redirects: Vec<String>,
    created: i64,
}

/// A program the user let in. Tokens are kept as hashes only.
#[derive(Serialize, Deserialize, Clone)]
struct Grant {
    id: String,
    client: String,
    name: String,
    access: String,
    access_until: i64,
    refresh: String,
    refresh_until: i64,
    created: i64,
    #[serde(default)]
    used: i64,
}

struct Code {
    client: String,
    name: String,
    redirect: String,
    challenge: String,
    until: i64,
}

/// For the settings: a program that may come in.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GrantInfo {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub used: i64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn random(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    format!(
        "{prefix}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

fn hash(token: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn enabled(app: &AppHandle) -> bool {
    app.state::<AppState>().store.settings().mcp.oauth
}

/// The stored clients and grants, to read or change; changes are saved.
fn with<T>(app: &AppHandle, change: bool, f: impl FnOnce(&mut Data) -> T) -> T {
    let st = app.state::<AppState>();
    let mut guard = st.mcp.auth.data.lock().unwrap();
    let data = guard.get_or_insert_with(|| {
        st.store
            .secret(STORE_KEY)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    });
    let out = f(data);
    if change {
        if let Ok(s) = serde_json::to_string(data) {
            if let Err(e) = st.store.set_secret(STORE_KEY, &s) {
                log::warn!("mcp oauth: {e:#}");
            }
        }
    }
    out
}

/// The secrets were read anew (unlocked, another computer).
pub fn reload(app: &AppHandle) {
    *app.state::<AppState>().mcp.auth.data.lock().unwrap() = None;
}

/// The program behind a token, if it is one Vistivka gave and still valid.
pub fn check(app: &AppHandle, token: &str) -> Option<String> {
    if !enabled(app) || token.is_empty() {
        return None;
    }
    let h = hash(token);
    let t = now();
    with(app, false, |d| {
        let g = d
            .grants
            .iter_mut()
            .find(|g| g.access == h && g.access_until > t)?;
        g.used = t;
        Some(g.name.clone())
    })
}

// ---- URLs and forms ---------------------------------------------------------------

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
                {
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

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|c| match c {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (c as char).to_string()
            }
            _ => format!("%{c:02X}"),
        })
        .collect()
}

pub fn form(s: &str) -> HashMap<String, String> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// Host and the rest of a loopback http address: ("127.0.0.1", "/callback").
fn loopback(u: &str) -> Option<(String, String)> {
    let rest = u.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = if authority.starts_with('[') {
        authority.split(']').next().map(|h| format!("{h}]"))?
    } else {
        authority.split(':').next()?.to_string()
    };
    let host = host.to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]").then(|| (host, path.to_string()))
}

/// Where a program may be sent back: this computer (any port, RFC 8252), or a
/// program's own scheme. Never a web site.
fn redirect_ok(u: &str) -> bool {
    if u.len() > 500 || u.contains(['#', ' ', '\n', '\r']) {
        return false;
    }
    if u.to_ascii_lowercase().starts_with("http://") {
        return loopback(u).is_some();
    }
    let Some((scheme, _)) = u.split_once(':') else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    scheme.len() > 1
        && scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && !matches!(
            scheme.as_str(),
            "https"
                | "javascript"
                | "data"
                | "file"
                | "vbscript"
                | "about"
                | "blob"
                | "ftp"
                | "ws"
                | "wss"
        )
}

/// The registered address this one stands for (a loopback one on another port counts).
fn redirect_matches(registered: &[String], given: &str) -> bool {
    registered.iter().any(|r| {
        r == given || matches!((loopback(r), loopback(given)), (Some(a), Some(b)) if a == b)
    })
}

fn with_params(base: &str, params: &[(&str, &str)]) -> String {
    let q: Vec<String> = params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{}", q.join("&"))
}

fn oauth_error(status: u16, error: &str, description: &str) -> Response {
    Response::json(
        status,
        &json!({ "error": error, "error_description": description }),
    )
}

fn redirect(to: &str) -> Response {
    let mut r = Response::text(302, "Redirecting…");
    r.headers.push(("Location", to.to_string()));
    r
}

// ---- the endpoints ---------------------------------------------------------------------

pub fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// RFC 9728: where to get a token for /mcp.
pub fn resource_metadata(app: &AppHandle, port: u16) -> Response {
    let b = base(port);
    let servers: Vec<String> = if enabled(app) {
        vec![b.clone()]
    } else {
        vec![]
    };
    Response::json(
        200,
        &json!({
            "resource": format!("{b}/mcp"),
            "authorization_servers": servers,
            "bearer_methods_supported": ["header"],
            "resource_name": "Vistivka",
        }),
    )
}

/// RFC 8414.
pub fn server_metadata(app: &AppHandle, port: u16) -> Response {
    if !enabled(app) {
        return Response::text(404, "OAuth is off in Vistivka (Settings → MCP server)");
    }
    let b = base(port);
    Response::json(
        200,
        &json!({
            "issuer": b,
            "authorization_endpoint": format!("{b}/authorize"),
            "token_endpoint": format!("{b}/token"),
            "registration_endpoint": format!("{b}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": ["mail"],
        }),
    )
}

/// RFC 7591: a program introduces itself.
pub fn register(app: &AppHandle, body: &[u8]) -> Response {
    if !enabled(app) {
        return Response::text(404, "OAuth is off in Vistivka");
    }
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return oauth_error(400, "invalid_client_metadata", "JSON expected");
    };
    let redirects: Vec<String> = v
        .get("redirect_uris")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if redirects.is_empty() || redirects.len() > 10 || !redirects.iter().all(|r| redirect_ok(r)) {
        return oauth_error(
            400,
            "invalid_redirect_uri",
            "redirect_uris: addresses on this computer (http://127.0.0.1, http://localhost) or the program's own scheme",
        );
    }
    let name: String = v
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("AI program")
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let client = Client {
        id: random("lsc_"),
        name: name.clone(),
        redirects: redirects.clone(),
        created: now(),
    };
    let id = client.id.clone();
    with(app, true, |d| {
        // Old introductions that never led anywhere make room.
        while d.clients.len() >= MAX_CLIENTS {
            let used: Vec<String> = d.grants.iter().map(|g| g.client.clone()).collect();
            match d.clients.iter().position(|c| !used.contains(&c.id)) {
                Some(i) => {
                    d.clients.remove(i);
                }
                None => {
                    d.clients.remove(0);
                }
            }
        }
        d.clients.push(client);
    });
    Response::json(
        201,
        &json!({
            "client_id": id,
            "client_name": name,
            "redirect_uris": redirects,
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }),
    )
}

/// The browser comes here; it waits while the user answers in Vistivka.
pub async fn authorize(app: &AppHandle, query: &str) -> Response {
    if !enabled(app) {
        return Response::text(
            404,
            "Vistivka: access by OAuth is off (Settings → MCP server).",
        );
    }
    let q = form(query);
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let client_id = get("client_id");
    let given = get("redirect_uri");
    let Some(client) = with(app, false, |d| {
        d.clients.iter().find(|c| c.id == client_id).cloned()
    }) else {
        return Response::text(
            400,
            "Vistivka: unknown client_id. The program has to register again.",
        );
    };
    let redirect_uri = if given.is_empty() && client.redirects.len() == 1 {
        client.redirects[0].clone()
    } else if redirect_matches(&client.redirects, given) {
        given.to_string()
    } else {
        return Response::text(
            400,
            "Vistivka: redirect_uri is not one the program registered.",
        );
    };
    let state = get("state");
    let fail = |error: &str, what: &str| {
        redirect(&with_params(
            &redirect_uri,
            &[
                ("error", error),
                ("error_description", what),
                ("state", state),
            ],
        ))
    };
    if get("response_type") != "code" {
        return fail("unsupported_response_type", "response_type=code");
    }
    let challenge = get("code_challenge");
    if challenge.len() < 43 || get("code_challenge_method") != "S256" {
        return fail("invalid_request", "PKCE with S256 is required");
    }
    let target = loopback(&redirect_uri)
        .map(|(h, _)| h)
        .unwrap_or_else(|| redirect_uri.split(':').next().unwrap_or("").to_string() + ":");
    let ask = Ask {
        tool: "connect".into(),
        client: client.name.clone(),
        target: Some(target),
        ..Default::default()
    };
    match mcp::ask_user(app, ask, APPROVE_WAIT).await {
        Some(true) => {}
        Some(false) => return fail("access_denied", "The user declined in Vistivka."),
        None => return fail("access_denied", "The user did not answer in Vistivka."),
    }
    let code = random("lsk_");
    {
        let st = app.state::<AppState>();
        let mut codes = st.mcp.auth.codes.lock().unwrap();
        let t = now();
        codes.retain(|_, c| c.until > t);
        codes.insert(
            code.clone(),
            Code {
                client: client.id.clone(),
                name: client.name.clone(),
                redirect: redirect_uri.clone(),
                challenge: challenge.to_string(),
                until: t + CODE_TTL,
            },
        );
    }
    redirect(&with_params(
        &redirect_uri,
        &[("code", &code), ("state", state)],
    ))
}

fn pkce_ok(verifier: &str, challenge: &str) -> bool {
    if !(43..=128).contains(&verifier.len()) {
        return false;
    }
    let d = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    let mine = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(d.as_ref());
    mine.len() == challenge.len()
        && mine
            .bytes()
            .zip(challenge.bytes())
            .fold(0u8, |a, (x, y)| a | (x ^ y))
            == 0
}

fn issue(app: &AppHandle, client: &str, name: &str, replace: Option<&str>) -> Response {
    let (access, refresh) = (random("lsa_"), random("lsr_"));
    let t = now();
    let grant = Grant {
        id: replace
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string()),
        client: client.to_string(),
        name: name.to_string(),
        access: hash(&access),
        access_until: t + ACCESS_TTL,
        refresh: hash(&refresh),
        refresh_until: t + REFRESH_TTL,
        created: t,
        used: t,
    };
    with(app, true, |d| {
        d.grants.retain(|g| g.refresh_until > t);
        match d.grants.iter_mut().find(|g| g.id == grant.id) {
            Some(g) => {
                let created = g.created;
                *g = grant;
                g.created = created;
            }
            None => d.grants.push(grant),
        }
    });
    let _ = tauri::Emitter::emit(app, "mcp-grants", ());
    Response::json(
        200,
        &json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": ACCESS_TTL / 1000,
            "refresh_token": refresh,
            "scope": "mail",
        }),
    )
}

/// RFC 6749 §4.1.3 and §6.
pub fn token(app: &AppHandle, body: &[u8]) -> Response {
    if !enabled(app) {
        return oauth_error(400, "invalid_grant", "OAuth is off in Vistivka");
    }
    let f = form(&String::from_utf8_lossy(body));
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    match get("grant_type") {
        "authorization_code" => {
            let code = {
                let st = app.state::<AppState>();
                let c = st.mcp.auth.codes.lock().unwrap().remove(get("code"));
                c
            };
            let Some(c) = code.filter(|c| c.until > now()) else {
                return oauth_error(400, "invalid_grant", "unknown or expired code");
            };
            if (!get("client_id").is_empty() && get("client_id") != c.client)
                || (!get("redirect_uri").is_empty() && get("redirect_uri") != c.redirect)
            {
                return oauth_error(
                    400,
                    "invalid_grant",
                    "client_id or redirect_uri do not match",
                );
            }
            if !pkce_ok(get("code_verifier"), &c.challenge) {
                return oauth_error(400, "invalid_grant", "code_verifier does not match");
            }
            issue(app, &c.client, &c.name, None)
        }
        "refresh_token" => {
            let h = hash(get("refresh_token"));
            let t = now();
            let found = with(app, false, |d| {
                d.grants
                    .iter()
                    .find(|g| g.refresh == h && g.refresh_until > t)
                    .map(|g| (g.id.clone(), g.client.clone(), g.name.clone()))
            });
            match found {
                Some((id, client, name))
                    if get("client_id").is_empty() || get("client_id") == client =>
                {
                    issue(app, &client, &name, Some(&id))
                }
                _ => oauth_error(400, "invalid_grant", "unknown or expired refresh_token"),
            }
        }
        _ => oauth_error(
            400,
            "unsupported_grant_type",
            "authorization_code or refresh_token",
        ),
    }
}

// ---- for the settings -------------------------------------------------------------------

#[tauri::command]
pub fn mcp_grants(app: AppHandle) -> Vec<GrantInfo> {
    let t = now();
    with(&app, false, |d| {
        d.grants
            .iter()
            .filter(|g| g.refresh_until > t)
            .map(|g| GrantInfo {
                id: g.id.clone(),
                name: g.name.clone(),
                created: g.created,
                used: g.used,
            })
            .collect()
    })
}

/// Cut a program off: its tokens stop working at once.
#[tauri::command]
pub fn mcp_revoke(app: AppHandle, id: String) -> Vec<GrantInfo> {
    with(&app, true, |d| d.grants.retain(|g| g.id != id));
    let _ = tauri::Emitter::emit(&app, "mcp-grants", ());
    mcp_grants(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_and_urls() {
        let f = form("a=1&b=x+y%20z&c=%D0%AF&d");
        assert_eq!(f["a"], "1");
        assert_eq!(f["b"], "x y z");
        assert_eq!(f["c"], "Я");
        assert_eq!(f["d"], "");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(encode("a b/я"), "a%20b%2F%D1%8F");
        assert_eq!(
            with_params(
                "http://127.0.0.1:5000/cb?x=1",
                &[("code", "c/1"), ("state", "")]
            ),
            "http://127.0.0.1:5000/cb?x=1&code=c%2F1"
        );
    }

    #[test]
    fn where_programs_may_be_sent_back() {
        assert!(redirect_ok("http://127.0.0.1:33418/callback"));
        assert!(redirect_ok("http://localhost/oauth"));
        assert!(redirect_ok("http://[::1]:8080/"));
        assert!(redirect_ok(
            "cursor://anysphere.cursor-retrieval/oauth/callback"
        ));
        assert!(!redirect_ok("https://evil.example/cb"));
        assert!(!redirect_ok("http://localhost.evil.example/cb"));
        assert!(!redirect_ok("http://127.0.0.1.nip.io/cb"));
        assert!(!redirect_ok("javascript:alert(1)"));
        assert!(!redirect_ok("data:text/html,x"));
        assert!(!redirect_ok("http://127.0.0.1/cb#frag"));
        // Another port of the same loopback address is the same one.
        let reg = vec!["http://127.0.0.1:1111/callback".to_string()];
        assert!(redirect_matches(&reg, "http://127.0.0.1:2222/callback"));
        assert!(!redirect_matches(&reg, "http://127.0.0.1:2222/other"));
        assert!(!redirect_matches(&reg, "http://localhost:1111/callback"));
    }

    #[test]
    fn pkce() {
        // RFC 7636, appendix B.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert!(pkce_ok(v, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!pkce_ok(v, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cX"));
        assert!(!pkce_ok(
            "short",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        ));
    }
}
