//! OAuth 2.0 sign-in for mail services that refuse plain passwords (Gmail).
//!
//! Desktop flow per RFC 8252: the browser opens the provider's consent page
//! (with PKCE), and the provider redirects back to a one-shot HTTP listener on
//! 127.0.0.1 that takes the code and trades it for tokens. If the redirect
//! can't reach the app, the user pastes the final address (or the bare code)
//! into the dialog instead. The refresh token is kept like a password, in the
//! OS keyring; access tokens live only in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::mailparse::escape_html;
use crate::models::{Account, Settings};
use crate::store::Store;
use crate::{net, tray, AppState};

/// Prefix of errors only a new browser sign-in can fix; the UI looks for it.
pub const REAUTH: &str = "REAUTH";
/// Error when no OAuth client is configured; the UI shows the setup fields.
pub const NO_CLIENT: &str = "NO_CLIENT";

/// Google Calendar over CalDAV and Google Contacts over CardDAV. Asked for with
/// the mail; the user may untick them, and then calendars and contacts need a
/// new sign-in (only the mail one is required).
pub const GOOGLE_CAL: &str = "https://www.googleapis.com/auth/calendar";
pub const GOOGLE_CARD: &str = "https://www.googleapis.com/auth/carddav";

/// How long a started sign-in waits for the browser.
const FLOW_TTL: Duration = Duration::from_secs(15 * 60);

// ---- providers ---------------------------------------------------------------

#[derive(Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    auth_url: &'static str,
    token_host: &'static str,
    token_path: &'static str,
    scope: &'static str,
    /// The scope IMAP/SMTP need; Google lets the user untick it on the consent page.
    mail_scope: &'static str,
    extra: &'static [(&'static str, &'static str)],
    client_id: String,
    client_secret: String,
}

/// Provider for an IMAP server, if it supports browser sign-in.
pub fn provider_for_host(host: &str) -> Option<&'static str> {
    let h = host.trim().to_ascii_lowercase();
    (h == "imap.gmail.com" || h == "imap.googlemail.com").then_some("google")
}

fn google_client(settings: &Settings) -> (String, String) {
    if !settings.google_client_id.trim().is_empty() {
        return (
            settings.google_client_id.trim().into(),
            settings.google_client_secret.trim().into(),
        );
    }
    (
        option_env!("VISTIVKA_GOOGLE_CLIENT_ID")
            .unwrap_or("")
            .into(),
        option_env!("VISTIVKA_GOOGLE_CLIENT_SECRET")
            .unwrap_or("")
            .into(),
    )
}

/// Whether this build carries its own OAuth client for the provider.
pub fn builtin_client(id: &str) -> bool {
    id == "google" && option_env!("VISTIVKA_GOOGLE_CLIENT_ID").is_some_and(|s| !s.is_empty())
}

pub fn provider(id: &str, settings: &Settings) -> Result<Provider> {
    match id {
        "google" => {
            let (client_id, client_secret) = google_client(settings);
            if client_id.is_empty() {
                bail!(NO_CLIENT);
            }
            Ok(Provider {
                id: "google",
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                token_host: "oauth2.googleapis.com",
                token_path: "/token",
                // openid+email: the token response then says which account signed in.
                scope: "https://mail.google.com/ https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/carddav openid email",
                mail_scope: "https://mail.google.com/",
                // offline + consent: always hand out a refresh token. A new sign-in
                // keeps what the account allowed before.
                extra: &[
                    ("access_type", "offline"),
                    ("prompt", "consent"),
                    ("include_granted_scopes", "true"),
                ],
                client_id,
                client_secret,
            })
        }
        _ => bail!("unknown OAuth provider: {id}"),
    }
}

// ---- tokens --------------------------------------------------------------------

struct Tokens {
    access: String,
    refresh: Option<String>,
    expires_at: Instant,
    email: Option<String>,
    /// What the user allowed, if the provider says.
    scope: Option<String>,
}

async fn token_request(p: &Provider, grant: &[(&str, &str)]) -> Result<Tokens> {
    let mut form: Vec<(&str, &str)> = vec![("client_id", &p.client_id)];
    if !p.client_secret.is_empty() {
        form.push(("client_secret", &p.client_secret));
    }
    form.extend_from_slice(grant);
    let (status, body) = net::https_post_form(p.token_host, p.token_path, &form)
        .await
        .with_context(|| format!("{} token endpoint", p.token_host))?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| anyhow!("{}: HTTP {status}", p.token_host))?;
    if let Some(code) = v["error"].as_str() {
        let desc = v["error_description"].as_str().unwrap_or("");
        if code == "invalid_grant" {
            bail!("{REAUTH}: {code} {desc}");
        }
        bail!("{code} {desc}");
    }
    let access = v["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("no access token in response"))?;
    // Granular consent: the user may have left the mail permission unticked. The
    // token is then valid but IMAP/SMTP refuse it as "invalid credentials".
    if let Some(granted) = v["scope"].as_str() {
        if !granted.split_whitespace().any(|s| s == p.mail_scope) {
            bail!("{REAUTH}: OAUTH_SCOPE (granted: {granted})");
        }
    }
    let expires_in = v["expires_in"].as_u64().unwrap_or(3600);
    Ok(Tokens {
        access: access.to_string(),
        refresh: v["refresh_token"].as_str().map(str::to_string),
        // Renew a minute early so a token never expires mid-login.
        expires_at: Instant::now() + Duration::from_secs(expires_in.saturating_sub(60)),
        email: v["id_token"].as_str().and_then(jwt_email),
        scope: v["scope"].as_str().map(str::to_string),
    })
}

/// `email` claim of an ID token. It came straight from the token endpoint over
/// TLS, so the signature needs no check (OpenID Connect Core 3.1.3.7).
fn jwt_email(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v["email"].as_str().map(str::to_string)
}

/// An access token, until when it is good, and what it allows.
type Cached = (String, Instant, Option<String>);
type Slot = Arc<tokio::sync::Mutex<Option<Cached>>>;

/// Access-token cache, one slot per refresh token; the slot's lock also makes
/// concurrent connections wait for a single refresh.
fn slot(refresh: &str) -> Slot {
    static SLOTS: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();
    SLOTS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(refresh.to_string())
        .or_default()
        .clone()
}

/// Where an account's access tokens come from.
#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    pub provider: Provider,
    pub refresh_token: String,
}

impl Source {
    pub async fn access_token(&self) -> Result<String> {
        let slot = slot(&self.refresh_token);
        let mut cached = slot.lock().await;
        if let Some((token, exp, _)) = cached.as_ref() {
            if Instant::now() < *exp {
                return Ok(token.clone());
            }
        }
        let t = token_request(
            &self.provider,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.refresh_token),
            ],
        )
        .await?;
        *cached = Some((t.access.clone(), t.expires_at, t.scope));
        Ok(t.access)
    }

    /// Whether the sign-in lets Vistivka use this too (calendars, contacts).
    /// When the provider does not say, it is tried.
    pub async fn allows(&self, scope: &str) -> Result<bool> {
        if self.cached_allows(scope).await? {
            return Ok(true);
        }
        // A token from before the permission was given: ask for a fresh one once.
        self.invalidate().await;
        self.cached_allows(scope).await
    }

    async fn cached_allows(&self, scope: &str) -> Result<bool> {
        self.access_token().await?;
        let cached = slot(&self.refresh_token);
        let cached = cached.lock().await;
        Ok(cached
            .as_ref()
            .and_then(|(_, _, s)| s.as_deref())
            .is_none_or(|s| s.split_whitespace().any(|x| x == scope)))
    }

    /// The server refused the cached token: get a fresh one next time.
    pub async fn invalidate(&self) {
        *slot(&self.refresh_token).lock().await = None;
    }
}

/// How an account proves who it is to IMAP and SMTP.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    Password(String),
    OAuth(Source),
}

impl Auth {
    /// `(secret, is_oauth)`: the password, or a current access token.
    pub async fn secret(&self) -> Result<(String, bool)> {
        match self {
            Auth::Password(p) => Ok((p.clone(), false)),
            Auth::OAuth(s) => Ok((s.access_token().await?, true)),
        }
    }
}

pub fn auth_for(store: &Store, acc: &Account) -> Result<Auth> {
    let secret = store.password(&acc.id)?;
    match &acc.oauth {
        Some(p) => Ok(Auth::OAuth(Source {
            provider: provider(p, &store.settings())?,
            refresh_token: secret,
        })),
        None => Ok(Auth::Password(secret)),
    }
}

/// SASL XOAUTH2 initial response (Google and Microsoft use the same format).
pub fn xoauth2(user: &str, token: &str) -> String {
    format!("user={user}\x01auth=Bearer {token}\x01\x01")
}

// ---- browser sign-in -----------------------------------------------------------

struct Flow {
    provider: Provider,
    verifier: String,
    state: String,
    redirect_uri: String,
    /// A code is being exchanged: the listener and a pasted address must not both use it.
    busy: bool,
    done: Option<Done>,
    server: Option<tauri::async_runtime::JoinHandle<()>>,
    created: Instant,
}

#[derive(Clone)]
pub struct Done {
    pub refresh: String,
    pub email: Option<String>,
}

#[derive(Default)]
pub struct Flows(Mutex<HashMap<String, Flow>>);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStart {
    pub flow_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowResult {
    pub flow_id: String,
    pub ok: bool,
    /// The address that actually signed in.
    pub email: Option<String>,
    pub error: Option<String>,
}

impl Flows {
    /// Tokens of a finished sign-in, for testing or saving an account.
    pub fn done(&self, flow_id: &str) -> Result<Done> {
        self.0
            .lock()
            .unwrap()
            .get(flow_id)
            .and_then(|f| f.done.clone())
            .ok_or_else(|| anyhow!("{REAUTH}: browser sign-in not finished"))
    }

    pub fn remove(&self, flow_id: &str) {
        if let Some(f) = self.0.lock().unwrap().remove(flow_id) {
            if let Some(h) = f.server {
                h.abort();
            }
        }
    }

    fn stop_server(&self, flow_id: &str) {
        if let Some(h) = self
            .0
            .lock()
            .unwrap()
            .get_mut(flow_id)
            .and_then(|f| f.server.take())
        {
            h.abort();
        }
    }
}

pub async fn begin(app: &AppHandle, provider_id: &str, login_hint: &str) -> Result<FlowStart> {
    let st = app.state::<AppState>();
    let provider = provider(provider_id, &st.store.settings())?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("local sign-in listener")?;
    let redirect_uri = format!("http://127.0.0.1:{}", listener.local_addr()?.port());

    let verifier = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        verifier.as_bytes(),
    ));
    let state = uuid::Uuid::new_v4().simple().to_string();
    let flow_id = uuid::Uuid::new_v4().simple().to_string();

    let mut q: Vec<(&str, &str)> = vec![
        ("client_id", &provider.client_id),
        ("redirect_uri", &redirect_uri),
        ("response_type", "code"),
        ("scope", provider.scope),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
    ];
    q.extend_from_slice(provider.extra);
    let hint = login_hint.trim();
    if hint.contains('@') {
        q.push(("login_hint", hint));
    }
    let url = format!("{}?{}", provider.auth_url, net::form_encode(&q));

    {
        let mut flows = st.oauth.0.lock().unwrap();
        // Forget sign-ins the user walked away from.
        flows.retain(|_, f| {
            let keep = f.created.elapsed() < FLOW_TTL * 2;
            if !keep {
                if let Some(h) = f.server.take() {
                    h.abort();
                }
            }
            keep
        });
        flows.insert(
            flow_id.clone(),
            Flow {
                provider,
                verifier,
                state,
                redirect_uri,
                busy: false,
                done: None,
                server: None,
                created: Instant::now(),
            },
        );
    }
    let server = tauri::async_runtime::spawn(serve(app.clone(), flow_id.clone(), listener));
    if let Some(f) = st.oauth.0.lock().unwrap().get_mut(&flow_id) {
        f.server = Some(server);
    }
    Ok(FlowStart { flow_id, url })
}

/// Finish with what the user pasted: the address the browser ended up on,
/// or just the code.
pub async fn complete(app: &AppHandle, flow_id: &str, input: &str) -> FlowResult {
    let input = input.trim();
    let (code, state, error) = if input.contains("code=") || input.contains("error=") {
        let q = input.split_once('?').map_or(input, |(_, q)| q);
        let q = q.split('#').next().unwrap_or(q);
        let params = net::parse_query(q);
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        (get("code"), get("state"), get("error"))
    } else {
        (Some(input.to_string()), None, None)
    };
    let result = finish(app, flow_id, code, state, error).await;
    if result.ok {
        app.state::<AppState>().oauth.stop_server(flow_id);
    }
    result
}

async fn finish(
    app: &AppHandle,
    flow_id: &str,
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
) -> FlowResult {
    match exchange(app, flow_id, code, state, error).await {
        Ok(email) => FlowResult {
            flow_id: flow_id.into(),
            ok: true,
            email,
            error: None,
        },
        Err(e) => {
            let msg = format!("{e:#}");
            let msg = msg
                .strip_prefix(&format!("{REAUTH}: "))
                .unwrap_or(&msg)
                .to_string();
            FlowResult {
                flow_id: flow_id.into(),
                ok: false,
                email: None,
                error: Some(msg),
            }
        }
    }
}

async fn exchange(
    app: &AppHandle,
    flow_id: &str,
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
) -> Result<Option<String>> {
    let st = app.state::<AppState>();
    let (provider, verifier, redirect_uri, code) = {
        let mut flows = st.oauth.0.lock().unwrap();
        let f = flows
            .get_mut(flow_id)
            .ok_or_else(|| anyhow!("OAUTH_EXPIRED"))?;
        if let Some(d) = &f.done {
            return Ok(d.email.clone());
        }
        if f.busy {
            bail!("OAUTH_BUSY");
        }
        if let Some(e) = error.filter(|e| !e.is_empty()) {
            bail!("{e}");
        }
        if state.as_ref().is_some_and(|s| *s != f.state) {
            bail!("OAUTH_STATE");
        }
        let code = code
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| anyhow!("OAUTH_NO_CODE"))?;
        f.busy = true;
        (
            f.provider.clone(),
            f.verifier.clone(),
            f.redirect_uri.clone(),
            code.trim().to_string(),
        )
    };

    let res = token_request(
        &provider,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("code_verifier", &verifier),
        ],
    )
    .await
    .and_then(|t| match t.refresh.clone() {
        Some(r) => Ok((t, r)),
        None => Err(anyhow!("OAUTH_NO_REFRESH")),
    });

    let (tokens, refresh) = match res {
        Ok(v) => v,
        Err(e) => {
            if let Some(f) = st.oauth.0.lock().unwrap().get_mut(flow_id) {
                f.busy = false;
            }
            return Err(e);
        }
    };
    *slot(&refresh).lock().await = Some((
        tokens.access.clone(),
        tokens.expires_at,
        tokens.scope.clone(),
    ));
    let email = tokens.email.clone();
    if let Some(f) = st.oauth.0.lock().unwrap().get_mut(flow_id) {
        f.busy = false;
        f.done = Some(Done {
            refresh,
            email: email.clone(),
        });
    }
    Ok(email)
}

/// One-shot listener for the provider's redirect to http://127.0.0.1:<port>/?code=…
async fn serve(app: AppHandle, flow_id: String, listener: TcpListener) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<(TcpStream, String)>(4);
    let deadline = tokio::time::sleep(FLOW_TTL);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return,
            accepted = listener.accept() => {
                // Browsers open spare connections that never send anything:
                // read each one on its own so they can't hold up the real one.
                if let Ok((sock, _)) = accepted {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let mut sock = sock;
                        if let Some(target) = read_target(&mut sock).await {
                            let _ = tx.send((sock, target)).await;
                        }
                    });
                }
            }
            Some((mut sock, target)) = rx.recv() => {
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let params = net::parse_query(query);
                let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
                if path != "/" || (get("code").is_none() && get("error").is_none()) {
                    let _ = respond(&mut sock, 404, "").await;
                    continue;
                }
                let result = finish(&app, &flow_id, get("code"), get("state"), get("error")).await;
                let lang = app.state::<AppState>().lang();
                let _ = respond(&mut sock, 200, &page(&lang, &result)).await;
                let _ = app.emit("oauth-done", &result);
                if result.ok {
                    tray::show_main(&app);
                }
                return;
            }
        }
    }
}

/// Request target of a GET (`/?code=…`), or None for anything else.
async fn read_target(sock: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let read = async {
        loop {
            let n = sock.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 32 * 1024 {
                break;
            }
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .ok()??;
    let text = String::from_utf8_lossy(&buf);
    let mut parts = text.lines().next()?.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    parts.next().map(str::to_string)
}

async fn respond(sock: &mut TcpStream, status: u16, html: &str) -> std::io::Result<()> {
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    sock.write_all(resp.as_bytes()).await?;
    sock.shutdown().await
}

/// Readable text for the error codes a redirect can end with.
fn describe<'a>(lang: &str, err: &'a str) -> &'a str {
    match (lang, err.split_whitespace().next().unwrap_or("")) {
        ("uk", "access_denied") => "Вхід скасовано або доступ не надано.",
        ("ru", "access_denied") => "Вход отменён или доступ не предоставлен.",
        ("de", "access_denied") => "Die Anmeldung wurde abgebrochen oder der Zugriff nicht erteilt.",
        ("de", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Dieser Link gehört zu einem anderen Anmeldeversuch – bitte neu beginnen.",
        ("de", "OAUTH_SCOPE") => "Der Zugriff auf E-Mails wurde nicht erteilt: Haken Sie auf der Google-Berechtigungsseite den Gmail-Punkt (oder „Alle auswählen“) an und melden Sie sich erneut an.",
        ("fr", "access_denied") => "La connexion a été annulée ou l'accès n'a pas été accordé.",
        ("fr", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Ce lien appartient à une autre tentative de connexion — recommencez.",
        ("fr", "OAUTH_SCOPE") => "L'accès au courrier n'a pas été accordé : sur la page d'autorisations de Google, cochez la ligne Gmail (ou « Tout sélectionner ») et reconnectez-vous.",
        ("es", "access_denied") => "Se canceló el inicio de sesión o no se concedió el acceso.",
        ("es", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Este enlace es de otro intento de inicio de sesión: empieza de nuevo.",
        ("es", "OAUTH_SCOPE") => "No se concedió acceso al correo: en la página de permisos de Google marca la opción de Gmail (o «Seleccionar todo») y vuelve a iniciar sesión.",
        ("it", "access_denied") => "Accesso annullato o autorizzazione non concessa.",
        ("it", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Questo link appartiene a un altro tentativo di accesso: ricomincia.",
        ("it", "OAUTH_SCOPE") => "L'accesso alla posta non è stato concesso: nella pagina delle autorizzazioni di Google seleziona la voce Gmail (o «Seleziona tutto») e accedi di nuovo.",
        ("pt", "access_denied") => "O login foi cancelado ou o acesso não foi concedido.",
        ("pt", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Este link é de outra tentativa de login — comece de novo.",
        ("pt", "OAUTH_SCOPE") => "O acesso ao e-mail não foi concedido: na página de permissões do Google, marque o item do Gmail (ou “Selecionar tudo”) e faça login de novo.",
        ("pl", "access_denied") => "Logowanie anulowano lub nie przyznano dostępu.",
        ("pl", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Ten link pochodzi z innej próby logowania — zacznij od nowa.",
        ("pl", "OAUTH_SCOPE") => "Nie przyznano dostępu do poczty: na stronie uprawnień Google zaznacz pozycję Gmail (lub „Zaznacz wszystko”) i zaloguj się ponownie.",
        ("nl", "access_denied") => "Het inloggen is geannuleerd of er is geen toegang verleend.",
        ("nl", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Deze link hoort bij een andere inlogpoging — begin opnieuw.",
        ("nl", "OAUTH_SCOPE") => "Er is geen toegang tot e-mail verleend: vink op de machtigingenpagina van Google het Gmail-onderdeel aan (of ‘Alles selecteren’) en log opnieuw in.",
        ("cs", "access_denied") => "Přihlášení bylo zrušeno nebo přístup nebyl udělen.",
        ("cs", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Tento odkaz patří k jinému pokusu o přihlášení – začněte znovu.",
        ("cs", "OAUTH_SCOPE") => "Přístup k poště nebyl udělen: na stránce oprávnění Google zaškrtněte položku Gmail (nebo „Vybrat vše“) a přihlaste se znovu.",
        (_, "access_denied") => "Sign-in was cancelled or access was not granted.",
        ("uk", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Це посилання від іншої спроби входу — почніть знову.",
        ("ru", "OAUTH_STATE" | "OAUTH_EXPIRED") => "Это ссылка от другой попытки входа — начните заново.",
        (_, "OAUTH_STATE" | "OAUTH_EXPIRED") => "This link belongs to another sign-in attempt — start again.",
        ("uk", "OAUTH_SCOPE") => "Доступ до пошти не надано: на сторінці дозволів Google позначте пункт про Gmail (або «Вибрати все») і увійдіть знову.",
        ("ru", "OAUTH_SCOPE") => "Доступ к почте не выдан: на странице разрешений Google отметьте пункт про Gmail (или «Выбрать все») и войдите заново.",
        (_, "OAUTH_SCOPE") => "Mail access was not granted: on Google's permissions page tick the Gmail item (or “Select all”) and sign in again.",
        _ => err,
    }
}

/// The page the browser shows after the redirect.
fn page(lang: &str, r: &FlowResult) -> String {
    let (title, text) = match (lang, r.ok) {
        ("uk", true) => (
            "Вхід виконано",
            "Можна закрити цю вкладку й повернутися до Vistivka.",
        ),
        ("uk", false) => (
            "Не вдалося увійти",
            "Поверніться до Vistivka і спробуйте ще раз.",
        ),
        ("ru", true) => (
            "Вход выполнен",
            "Можно закрыть эту вкладку и вернуться в Vistivka.",
        ),
        ("ru", false) => (
            "Не удалось войти",
            "Вернитесь в Vistivka и попробуйте ещё раз.",
        ),
        ("de", true) => (
            "Angemeldet",
            "Sie können diesen Tab schließen und zu Vistivka zurückkehren.",
        ),
        ("de", false) => (
            "Anmeldung fehlgeschlagen",
            "Kehren Sie zu Vistivka zurück und versuchen Sie es erneut.",
        ),
        ("fr", true) => (
            "Connexion réussie",
            "Vous pouvez fermer cet onglet et revenir à Vistivka.",
        ),
        ("fr", false) => ("Échec de la connexion", "Revenez à Vistivka et réessayez."),
        ("es", true) => (
            "Sesión iniciada",
            "Puedes cerrar esta pestaña y volver a Vistivka.",
        ),
        ("es", false) => (
            "No se pudo iniciar sesión",
            "Vuelve a Vistivka e inténtalo de nuevo.",
        ),
        ("it", true) => (
            "Accesso eseguito",
            "Puoi chiudere questa scheda e tornare a Vistivka.",
        ),
        ("it", false) => ("Accesso non riuscito", "Torna a Vistivka e riprova."),
        ("pt", true) => (
            "Login feito",
            "Você pode fechar esta aba e voltar ao Vistivka.",
        ),
        ("pt", false) => (
            "Não foi possível fazer login",
            "Volte ao Vistivka e tente de novo.",
        ),
        ("pl", true) => (
            "Zalogowano",
            "Możesz zamknąć tę kartę i wrócić do Vistivka.",
        ),
        ("pl", false) => (
            "Nie udało się zalogować",
            "Wróć do Vistivka i spróbuj ponownie.",
        ),
        ("nl", true) => (
            "Ingelogd",
            "Je kunt dit tabblad sluiten en teruggaan naar Vistivka.",
        ),
        ("nl", false) => (
            "Inloggen mislukt",
            "Ga terug naar Vistivka en probeer het opnieuw.",
        ),
        ("cs", true) => (
            "Přihlášení proběhlo",
            "Tuto kartu můžete zavřít a vrátit se do aplikace Vistivka.",
        ),
        ("cs", false) => (
            "Přihlášení se nezdařilo",
            "Vraťte se do aplikace Vistivka a zkuste to znovu.",
        ),
        (_, true) => (
            "Signed in",
            "You can close this tab and return to Vistivka.",
        ),
        (_, false) => ("Sign-in failed", "Go back to Vistivka and try again."),
    };
    let detail = match (&r.email, &r.error) {
        (_, Some(e)) => format!("<p class=\"d\">{}</p>", escape_html(describe(lang, e))),
        (Some(email), None) => format!("<p class=\"d\">{}</p>", escape_html(email)),
        _ => String::new(),
    };
    let (mark, color) = if r.ok {
        ("✓", "#2f9e6f")
    } else {
        ("!", "#d14b4b")
    };
    format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><title>Vistivka — {title}</title>\
<meta name=\"viewport\" content=\"width=device-width\"><style>\
body{{margin:0;height:100vh;display:grid;place-items:center;font:15px/1.5 system-ui,-apple-system,\"Segoe UI\",sans-serif;background:#f4f5f7;color:#1d2330}}\
@media (prefers-color-scheme:dark){{body{{background:#17191d;color:#e6e8ec}}.c{{background:#202329!important}}}}\
.c{{background:#fff;padding:36px 44px;border-radius:14px;box-shadow:0 6px 30px rgba(0,0,0,.08);text-align:center;max-width:440px}}\
.m{{width:52px;height:52px;border-radius:50%;margin:0 auto 14px;display:grid;place-items:center;color:#fff;font-size:26px;background:{color}}}\
h1{{font-size:20px;margin:0 0 6px}}p{{margin:4px 0}}.d{{opacity:.65;font-size:13px;word-break:break-word}}</style></head>\
<body><div class=\"c\"><div class=\"m\">{mark}</div><h1>{title}</h1><p>{text}</p>{detail}</div></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_email_from_id_token() {
        let payload =
            URL_SAFE_NO_PAD.encode(br#"{"email":"a.b@example.com","email_verified":true}"#);
        assert_eq!(
            jwt_email(&format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig")).as_deref(),
            Some("a.b@example.com")
        );
        assert_eq!(jwt_email("garbage"), None);
    }

    #[test]
    fn xoauth2_format() {
        assert_eq!(
            xoauth2("u@x.com", "tok"),
            "user=u@x.com\x01auth=Bearer tok\x01\x01"
        );
    }

    #[test]
    fn gmail_hosts_get_google() {
        assert_eq!(provider_for_host("IMAP.gmail.com "), Some("google"));
        assert_eq!(provider_for_host("imap.ukr.net"), None);
    }
}
