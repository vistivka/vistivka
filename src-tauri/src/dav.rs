//! CardDAV (RFC 6352) and CalDAV (RFC 4791): finding a server's address
//! books or calendars, listing, fetching and writing cards and events. What is
//! kept here is in `contacts` and `calendar`.

use std::time::Duration;

use anyhow::{anyhow, Result};
use base64::Engine;

use crate::net::{self, Response};
use crate::oauth::{self, Source};
use crate::AppState;

const TIMEOUT: Duration = Duration::from_secs(45);
/// Cards asked for in one addressbook-multiget.
const BATCH: usize = 100;

/// Address books or calendars.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Card,
    Cal,
}

impl Kind {
    fn ns(self) -> &'static str {
        match self {
            Kind::Card => "urn:ietf:params:xml:ns:carddav",
            Kind::Cal => "urn:ietf:params:xml:ns:caldav",
        }
    }
    /// The collection's resource type, its home set, the data property.
    fn collection(self) -> &'static str {
        match self {
            Kind::Card => "addressbook",
            Kind::Cal => "calendar",
        }
    }
    fn home(self) -> &'static str {
        match self {
            Kind::Card => "addressbook-home-set",
            Kind::Cal => "calendar-home-set",
        }
    }
    fn data(self) -> &'static str {
        match self {
            Kind::Card => "address-data",
            Kind::Cal => "calendar-data",
        }
    }
    fn mime(self) -> &'static str {
        match self {
            Kind::Card => "text/vcard; charset=utf-8",
            Kind::Cal => "text/calendar; charset=utf-8",
        }
    }
    fn well_known(self) -> &'static str {
        match self {
            Kind::Card => "/.well-known/carddav",
            Kind::Cal => "/.well-known/caldav",
        }
    }
}

/// How a server is told who is asking.
enum Auth {
    /// A user and password (over TLS, or a local server).
    Basic(String),
    /// A mail account's browser sign-in (Google).
    Bearer(Source),
}

pub struct Dav {
    auth: Auth,
    /// Google's servers: new contacts are POSTed, and If-None-Match is not understood.
    google: bool,
}

impl Dav {
    pub fn new(user: &str, password: &str) -> Self {
        let b = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        Self {
            auth: Auth::Basic(format!("Basic {b}")),
            google: false,
        }
    }

    /// With a mail account's sign-in, for Google Calendar and Google Contacts.
    pub fn oauth(source: Source) -> Self {
        let google = source.provider.id == "google";
        Self {
            auth: Auth::Bearer(source),
            google,
        }
    }

    pub fn is_google(&self) -> bool {
        self.google
    }

    /// Whether the sign-in allows this kind (the user may have unticked it).
    pub async fn check_scope(&self, kind: Kind) -> Result<()> {
        if let Auth::Bearer(s) = &self.auth {
            let scope = match kind {
                Kind::Cal => oauth::GOOGLE_CAL,
                Kind::Card => oauth::GOOGLE_CARD,
            };
            if !s.allows(scope).await? {
                return Err(anyhow!("{}: OAUTH_SCOPE_DAV", oauth::REAUTH));
            }
        }
        Ok(())
    }

    async fn authorization(&self) -> Result<String> {
        Ok(match &self.auth {
            Auth::Basic(b) => b.clone(),
            Auth::Bearer(s) => format!("Bearer {}", s.access_token().await?),
        })
    }

    /// One request; redirects followed (well-known addresses use them).
    async fn send(
        &self,
        method: &str,
        url: &str,
        extra: &[(&str, &str)],
        body: Option<(&str, String)>,
    ) -> Result<(String, Response)> {
        let mut url = url.to_string();
        let mut renewed = false;
        let mut redirects = 0;
        while redirects < 5 {
            let auth = self.authorization().await?;
            let mut headers = vec![("Authorization", auth.as_str())];
            headers.extend_from_slice(extra);
            let r = net::http_full(
                method,
                &url,
                &headers,
                body.as_ref().map(|(t, b)| (*t, b.clone().into_bytes())),
                TIMEOUT,
            )
            .await?;
            match (r.status, r.header("location")) {
                (301 | 302 | 303 | 307 | 308, Some(to)) => {
                    url = join(&url, to);
                    redirects += 1;
                }
                _ => {
                    if let Auth::Bearer(s) = &self.auth {
                        // A token the server no longer takes: one more try with a fresh one.
                        if r.status == 401 && !renewed {
                            s.invalidate().await;
                            renewed = true;
                            continue;
                        }
                        if r.status == 401 {
                            return Err(anyhow!(
                                "{}: the server did not accept the sign-in ({})",
                                oauth::REAUTH,
                                brief(&r.body)
                            ));
                        }
                        if r.status == 403 {
                            if let Some(e) = api_refusal(&r.body) {
                                return Err(e);
                            }
                        }
                    }
                    if r.status == 401 {
                        return Err(anyhow!(
                            "the server did not accept the user name or password"
                        ));
                    }
                    return Ok((url, r));
                }
            }
        }
        Err(anyhow!("too many redirects from {url}"))
    }

    async fn propfind(
        &self,
        url: &str,
        depth: &str,
        props: &str,
        kind: Kind,
    ) -> Result<(String, Vec<Res>)> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:x="{}" xmlns:a="http://apple.com/ns/ical/"><d:prop>{props}</d:prop></d:propfind>"#,
            kind.ns()
        );
        let (url, r) = self
            .send(
                "PROPFIND",
                url,
                &[("Depth", depth)],
                Some(("application/xml; charset=utf-8", body)),
            )
            .await?;
        if r.status != 207 {
            return Err(anyhow!(
                "{url}: the server answered {} to PROPFIND: {}",
                r.status,
                brief(&r.body)
            ));
        }
        Ok((url, multistatus(&r.body, kind)))
    }
}

/// How a calendar or address book reaches its server: as its mail account
/// (that account's password, or its Google sign-in), or with the password kept
/// for it under `secret_key`.
pub fn connect(
    state: &AppState,
    account: Option<&str>,
    user: &str,
    secret_key: &str,
) -> Result<Dav> {
    match account {
        Some(a) => {
            let acc = state.store.account(a)?;
            Ok(match oauth::auth_for(&state.store, &acc)? {
                oauth::Auth::OAuth(s) => Dav::oauth(s),
                oauth::Auth::Password(p) => Dav::new(user, &p),
            })
        }
        None => Ok(Dav::new(user, &state.store.secret(secret_key)?)),
    }
}

/// The mail account signs in through Google: its calendars and contacts are
/// found at Google's addresses. The Google login, which names them.
pub fn google_login(state: &AppState, account: Option<&str>) -> Option<String> {
    let acc = state.store.account(account?).ok()?;
    if acc.oauth.as_deref() != Some("google") {
        return None;
    }
    let user = acc.imap.username.trim();
    Some(
        if user.contains('@') {
            user
        } else {
            acc.email.trim()
        }
        .to_string(),
    )
}

/// Google's own errors: JSON from its APIs, GData XML from its CalDAV server.
/// The reason, if the body is one.
fn google_reason(body: &str) -> Option<(String, String)> {
    let b = body.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(b) {
        let msg = v["error"]["message"].as_str()?.to_string();
        let codes = v["error"]["details"].to_string() + &v["error"]["errors"].to_string();
        return Some((codes, msg));
    }
    if b.contains("schemas.google.com/g/2005") {
        let code = first(b, "code").map(text).unwrap_or_default();
        let reason = first(b, "internalReason").map(text).unwrap_or_default();
        let msg = if reason.is_empty() {
            code.clone()
        } else {
            reason
        };
        return Some((code, msg));
    }
    None
}

/// Google's 403 that is not about the item: the API is not switched on in the
/// OAuth client's project, or the sign-in lacks the permission. A WebDAV
/// refusal (a read-only calendar) is left to the caller.
fn api_refusal(body: &str) -> Option<anyhow::Error> {
    let (codes, msg) = google_reason(body)?;
    let all = format!("{codes} {msg}");
    if [
        "SERVICE_DISABLED",
        "accessNotConfigured",
        "has not been used",
        "is disabled",
    ]
    .iter()
    .any(|w| all.contains(w))
    {
        // The message names the API and the console page that switches it on.
        return Some(anyhow!("OAUTH_API_OFF: {msg}"));
    }
    if [
        "ACCESS_TOKEN_SCOPE_INSUFFICIENT",
        "insufficientPermissions",
        "insufficient authentication scopes",
    ]
    .iter()
    .any(|w| all.contains(w))
    {
        return Some(anyhow!("{}: OAUTH_SCOPE_DAV", oauth::REAUTH));
    }
    None
}

/// A server's answer in a few words, for an error message.
fn brief(body: &str) -> String {
    if let Some((_, msg)) = google_reason(body) {
        return msg;
    }
    let plain = regex::Regex::new(r"<[^>]*>")
        .unwrap()
        .replace_all(body, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    plain.chars().take(200).collect()
}

/// Where Google keeps an account's calendars (from its principal) or contacts.
pub fn google_url(email: &str, kind: Kind) -> String {
    match kind {
        Kind::Cal => format!(
            "https://apidata.googleusercontent.com/caldav/v2/{}/user",
            email.trim()
        ),
        Kind::Card => "https://www.googleapis.com/.well-known/carddav".into(),
    }
}

/// The account's own calendar, when its calendar list cannot be read.
fn google_primary(email: &str) -> String {
    format!(
        "https://apidata.googleusercontent.com/caldav/v2/{}/events",
        email.trim()
    )
}

/// An address book or calendar found on a server.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub url: String,
    pub name: String,
    pub read_only: bool,
    /// A calendar's color (#rrggbb), if the server says.
    pub color: Option<String>,
}

/// What a server's address is likely to be, from a mail address's domain.
pub fn guess(address: &str, kind: Kind) -> Option<String> {
    let domain = address.rsplit('@').next()?.trim().to_lowercase();
    let card = kind == Kind::Card;
    let url = match domain.as_str() {
        "fastmail.com" | "fastmail.fm" => {
            if card {
                "https://carddav.fastmail.com/"
            } else {
                "https://caldav.fastmail.com/"
            }
        }
        "icloud.com" | "me.com" | "mac.com" => {
            if card {
                "https://contacts.icloud.com/"
            } else {
                "https://caldav.icloud.com/"
            }
        }
        "yandex.ru" | "yandex.com" | "ya.ru" | "yandex.ua" => {
            if card {
                "https://carddav.yandex.ru/"
            } else {
                "https://caldav.yandex.ru/"
            }
        }
        "gmx.net" | "gmx.de" | "gmx.com" => {
            if card {
                "https://carddav.gmx.net/"
            } else {
                "https://caldav.gmx.net/"
            }
        }
        "web.de" => {
            if card {
                "https://carddav.web.de/"
            } else {
                "https://caldav.web.de/"
            }
        }
        "yahoo.com" | "ymail.com" | "rocketmail.com" => {
            if card {
                "https://carddav.address.yahoo.com/"
            } else {
                "https://caldav.calendar.yahoo.com/"
            }
        }
        "posteo.de" | "posteo.net" => "https://posteo.de:8443/",
        "mailbox.org" => "https://dav.mailbox.org/",
        "zoho.com" | "zohomail.com" => {
            if card {
                "https://contacts.zoho.com/"
            } else {
                "https://calendar.zoho.com/"
            }
        }
        _ => return None,
    };
    Some(url.to_string())
}

/// The address books or calendars at `url`: a server, a user's home, or one collection.
pub async fn discover(dav: &Dav, url: &str, kind: Kind) -> Result<Vec<Found>> {
    let mut url = url.trim().to_string();
    if !url.contains("://") {
        url = format!("https://{url}");
    }
    let u = net::parse_url(&url)?;
    // Only a server's address: its well-known one leads to the right place.
    if u.path == "/" || u.path.is_empty() {
        let wk = join(&url, kind.well_known());
        if let Ok((at, found)) = dav.propfind(&wk, "0", &props_find(kind), kind).await {
            if let Some(books) = from_found(dav, &at, &found, kind).await? {
                return Ok(books);
            }
        }
    }
    let (at, found) = dav.propfind(&url, "0", &props_find(kind), kind).await?;
    if let Some(books) = from_found(dav, &at, &found, kind).await? {
        return Ok(books);
    }
    // No principal or home said: perhaps the address is the home itself.
    let books = books_in(dav, &at, kind).await?;
    if books.is_empty() {
        return Err(anyhow!(
            "no {} were found at {url}",
            if kind == Kind::Card {
                "address books"
            } else {
                "calendars"
            }
        ));
    }
    Ok(books)
}

/// A Google account's calendars or its contacts.
pub async fn discover_google(dav: &Dav, email: &str, kind: Kind) -> Result<Vec<Found>> {
    dav.check_scope(kind).await?;
    let found = discover(dav, &google_url(email, kind), kind).await;
    if kind == Kind::Card {
        return found;
    }
    match found {
        Ok(f) if !f.is_empty() => Ok(f),
        // Sign-in and switched-off API errors say what to do; anything else: at
        // least the account's own calendar, if the list of them cannot be read.
        Err(e) if format!("{e:#}").contains("OAUTH") => Err(e),
        other => match discover(dav, &google_primary(email), kind).await {
            Ok(f) if !f.is_empty() => Ok(f),
            _ => other,
        },
    }
}

fn props_find(kind: Kind) -> String {
    format!(
        "<d:resourcetype/><d:displayname/><d:current-user-principal/><x:{}/><d:current-user-privilege-set/>{}",
        kind.home(),
        if kind == Kind::Cal { "<a:calendar-color/><x:supported-calendar-component-set/>" } else { "" }
    )
}

/// From a Depth 0 answer: this is a collection of the kind, or a principal /
/// home leads to them. None when it says neither.
async fn from_found(dav: &Dav, at: &str, found: &[Res], kind: Kind) -> Result<Option<Vec<Found>>> {
    let Some(me) = found.first() else {
        return Ok(None);
    };
    if me.is_book {
        return Ok(Some(vec![Found {
            url: at.to_string(),
            name: me.name.clone().unwrap_or_else(|| last_segment(at)),
            read_only: me.read_only,
            color: me.color.clone(),
        }]));
    }
    let mut home = me.home.clone();
    if home.is_none() {
        if let Some(principal) = &me.principal {
            let p = join(at, principal);
            let (pat, pres) = dav.propfind(&p, "0", &props_find(kind), kind).await?;
            home = pres
                .first()
                .and_then(|r| r.home.clone())
                .map(|h| join(&pat, &h));
        }
    } else {
        home = home.map(|h| join(at, &h));
    }
    match home {
        Some(h) => Ok(Some(books_in(dav, &h, kind).await?)),
        None => Ok(None),
    }
}

async fn books_in(dav: &Dav, home: &str, kind: Kind) -> Result<Vec<Found>> {
    let (at, found) = dav.propfind(home, "1", &props_find(kind), kind).await?;
    Ok(found
        .iter()
        // Calendars of tasks only are left out.
        .filter(|r| r.is_book && r.events)
        .map(|r| {
            let url = join(&at, &r.href);
            Found {
                name: r
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| last_segment(&url)),
                url,
                read_only: r.read_only,
                color: r.color.clone(),
            }
        })
        .collect())
}

/// Every item in a collection: its href (as the server wrote it) and etag. For
/// calendars, with `since` (20251211T000000Z), only events from then on.
pub async fn list(
    dav: &Dav,
    book: &str,
    kind: Kind,
    since: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let (at, found) = match (kind, since) {
        (Kind::Cal, Some(since)) => {
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{since}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
            );
            let (at, r) = dav
                .send(
                    "REPORT",
                    book,
                    &[("Depth", "1")],
                    Some(("application/xml; charset=utf-8", body)),
                )
                .await?;
            if r.status != 207 {
                return Err(anyhow!(
                    "{at}: the server answered {} to a calendar query: {}",
                    r.status,
                    brief(&r.body)
                ));
            }
            (at, multistatus(&r.body, kind))
        }
        _ => {
            dav.propfind(
                book,
                "1",
                "<d:getetag/><d:getcontenttype/><d:resourcetype/>",
                kind,
            )
            .await?
        }
    };
    let me = path_of(&at);
    let wanted = if kind == Kind::Card {
        "vcard"
    } else {
        "calendar"
    };
    Ok(found
        .into_iter()
        .filter(|r| !r.is_collection && path_of(&join(&at, &r.href)) != me)
        .filter(|r| {
            r.content_type
                .as_deref()
                .is_none_or(|t| t.to_lowercase().contains(wanted) || t.is_empty())
        })
        .map(|r| (r.href, r.etag.unwrap_or_default()))
        .collect())
}

/// These items: href, etag and text.
pub async fn fetch(
    dav: &Dav,
    book: &str,
    kind: Kind,
    hrefs: &[String],
) -> Result<Vec<(String, String, String)>> {
    let mut out = Vec::new();
    let multiget = if kind == Kind::Card {
        "addressbook-multiget"
    } else {
        "calendar-multiget"
    };
    for chunk in hrefs.chunks(BATCH) {
        let mut body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><x:{multiget} xmlns:d="DAV:" xmlns:x="{}"><d:prop><d:getetag/><x:{}/></d:prop>"#,
            kind.ns(),
            kind.data()
        );
        for h in chunk {
            body.push_str(&format!("<d:href>{}</d:href>", xml_escape(h)));
        }
        body.push_str(&format!("</x:{multiget}>"));
        let (_, r) = dav
            .send(
                "REPORT",
                book,
                &[("Depth", "1")],
                Some(("application/xml; charset=utf-8", body)),
            )
            .await?;
        if r.status == 207 {
            out.extend(
                multistatus(&r.body, kind)
                    .into_iter()
                    .filter_map(|x| Some((x.href, x.etag.unwrap_or_default(), x.data?))),
            );
            continue;
        }
        // No multiget: one by one.
        for h in chunk {
            let (_, r) = dav.send("GET", &join(book, h), &[], None).await?;
            if r.status == 200 {
                out.push((h.clone(), unquote_etag(r.header("etag")), r.body));
            }
        }
    }
    Ok(out)
}

pub enum Put {
    /// Written; the new etag if the server said it.
    Done(String),
    /// The card changed on the server meanwhile (or exists already).
    Conflict,
    /// The server does not allow changes here.
    Denied,
}

/// Write an item: a new one (`etag` None) only if nothing is there yet, a
/// known one only if it is still the version we have.
pub async fn put(dav: &Dav, url: &str, card: &str, etag: Option<&str>, kind: Kind) -> Result<Put> {
    let quoted;
    let cond = match etag {
        // Google supports no If-* but If-Match.
        None if dav.google => None,
        None => Some(("If-None-Match", "*")),
        Some("") => Some(("If-Match", "*")),
        Some(e) => {
            quoted = quote_etag(e);
            Some(("If-Match", quoted.as_str()))
        }
    };
    let headers: Vec<(&str, &str)> = cond.into_iter().collect();
    let (_, r) = dav
        .send("PUT", url, &headers, Some((kind.mime(), card.to_string())))
        .await?;
    Ok(match r.status {
        200..=299 => Put::Done(unquote_etag(r.header("etag"))),
        412 => Put::Conflict,
        403 | 405 => Put::Denied,
        s => return Err(anyhow!("{url}: the server answered {s} when saving")),
    })
}

/// A new card in a Google address book: Google names it itself (RFC 5995 POST).
/// Its href, if the answer says; else it is found by the next listing.
pub async fn post_card(dav: &Dav, book: &str, card: &str) -> Result<Option<String>> {
    let (at, r) = dav
        .send(
            "POST",
            book,
            &[],
            Some((Kind::Card.mime(), card.to_string())),
        )
        .await?;
    match r.status {
        200..=299 => Ok(r.header("location").map(|l| path_of(&join(&at, l)))),
        403 | 405 => Err(anyhow!(
            "{book}: the server does not allow new contacts here"
        )),
        s => Err(anyhow!("{book}: the server answered {s} when saving")),
    }
}

/// Delete an item unless it changed on the server since (then it stays).
pub async fn delete(dav: &Dav, url: &str, etag: &str) -> Result<()> {
    let quoted = quote_etag(etag);
    let headers: Vec<(&str, &str)> = if etag.is_empty() {
        vec![]
    } else {
        vec![("If-Match", quoted.as_str())]
    };
    let (_, r) = dav.send("DELETE", url, &headers, None).await?;
    match r.status {
        200..=299 | 404 | 410 | 412 => Ok(()),
        403 | 405 => Ok(()),
        s => Err(anyhow!("{url}: the server answered {s} when deleting")),
    }
}

/// Etags are compared as the server gave them, without quotes and W/.
pub fn unquote_etag(e: Option<&str>) -> String {
    e.unwrap_or("")
        .trim()
        .trim_start_matches("W/")
        .trim_matches('"')
        .to_string()
}

fn quote_etag(e: &str) -> String {
    format!("\"{}\"", e.trim_matches('"'))
}

// ---- addresses ---------------------------------------------------------------

/// scheme://host[:port] of an address.
fn origin(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let host = rest.split(['/', '?']).next().unwrap_or(rest);
    format!("{scheme}://{host}")
}

/// `href` (absolute, /path or relative) against `base`.
pub fn join(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    if href.starts_with('/') {
        return format!("{}{href}", origin(base));
    }
    let dir = match base.rfind('/') {
        Some(i) if i > base.find("://").map_or(0, |j| j + 2) => &base[..=i],
        _ => return format!("{}/{href}", origin(base)),
    };
    format!("{dir}{href}")
}

/// The path of an address, decoded and without a trailing "/", for comparing.
pub fn path_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = match rest.find('/') {
        Some(i) if url.contains("://") => &rest[i..],
        _ => rest,
    };
    let path = path.split('?').next().unwrap_or(path);
    net::url_decode(path).trim_end_matches('/').to_string()
}

fn last_segment(url: &str) -> String {
    path_of(url).rsplit('/').next().unwrap_or("").to_string()
}

/// Where a new item goes: the collection's address with a file name.
pub fn new_item_url(book: &str, uid: &str, ext: &str) -> String {
    let safe: String = uid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{}/{safe}.{ext}", book.trim_end_matches('/'))
}

// ---- XML ------------------------------------------------------------------------

/// One <response> of a multistatus, with the properties found (status 200).
#[derive(Debug, Default)]
pub struct Res {
    pub href: String,
    pub etag: Option<String>,
    pub name: Option<String>,
    pub is_book: bool,
    pub is_collection: bool,
    pub principal: Option<String>,
    pub home: Option<String>,
    pub data: Option<String>,
    pub content_type: Option<String>,
    pub read_only: bool,
    pub color: Option<String>,
    /// A calendar holds events (not only tasks); always true for address books.
    pub events: bool,
}

/// The inner texts of every <name> (any namespace prefix); "" for <name/>.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let re = regex::Regex::new(&format!(
        r"(?s)<(?:[\w.-]+:)?{name}(?:\s[^>]*?)?(?:/>|>(.*?)</(?:[\w.-]+:)?{name}\s*>)",
        name = regex::escape(name)
    ))
    .expect("element pattern");
    re.captures_iter(xml)
        .map(|c| c.get(1).map_or("", |m| m.as_str()))
        .collect()
}

fn first<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    elements(xml, name).into_iter().next()
}

fn text(s: &str) -> String {
    let s = s.trim();
    if let Some(inner) = s
        .strip_prefix("<![CDATA[")
        .and_then(|r| r.strip_suffix("]]>"))
    {
        return inner.to_string();
    }
    xml_unescape(s)
}

pub fn multistatus(xml: &str, kind: Kind) -> Vec<Res> {
    elements(xml, "response")
        .into_iter()
        .filter_map(|resp| {
            let mut r = Res {
                href: text(first(resp, "href")?),
                events: true,
                ..Default::default()
            };
            for ps in elements(resp, "propstat") {
                let ok = first(ps, "status").is_none_or(|s| s.contains(" 200"));
                if !ok {
                    continue;
                }
                if let Some(e) = first(ps, "getetag") {
                    r.etag = Some(unquote_etag(Some(&text(e))));
                }
                if let Some(n) = first(ps, "displayname") {
                    r.name = Some(text(n));
                }
                if let Some(t) = first(ps, "resourcetype") {
                    r.is_book = !elements(t, kind.collection()).is_empty();
                    r.is_collection = !elements(t, "collection").is_empty();
                }
                if let Some(p) = first(ps, "current-user-principal") {
                    r.principal = first(p, "href").map(text);
                }
                if let Some(h) = first(ps, kind.home()) {
                    r.home = first(h, "href").map(text);
                }
                if let Some(d) = first(ps, kind.data()) {
                    r.data = Some(text(d));
                }
                if let Some(c) = first(ps, "calendar-color") {
                    let c = text(c);
                    // #RRGGBBAA → #RRGGBB
                    r.color = Some(if c.len() == 9 { c[..7].to_string() } else { c })
                        .filter(|c| c.starts_with('#'));
                }
                if let Some(s) = first(ps, "supported-calendar-component-set") {
                    r.events = s.contains("VEVENT");
                }
                if let Some(c) = first(ps, "getcontenttype") {
                    r.content_type = Some(text(c));
                }
                if let Some(p) = first(ps, "current-user-privilege-set") {
                    let can = ["write", "write-content", "all", "bind"]
                        .iter()
                        .any(|w| !elements(p, w).is_empty());
                    r.read_only = !can;
                }
            }
            Some(r)
        })
        .collect()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let re = regex::Regex::new(r"&(#x[0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos);")
        .expect("entity pattern");
    re.replace_all(s, |c: &regex::Captures| {
        let e = &c[1];
        match e {
            "amp" => "&".to_string(),
            "lt" => "<".into(),
            "gt" => ">".into(),
            "quot" => "\"".into(),
            "apos" => "'".into(),
            _ => {
                let n = if let Some(h) = e.strip_prefix("#x") {
                    u32::from_str_radix(h, 16).ok()
                } else {
                    e[1..].parse().ok()
                };
                n.and_then(char::from_u32)
                    .map(String::from)
                    .unwrap_or_default()
            }
        }
    })
    .into_owned()
}

/// What to fetch and what to drop, comparing the server's list with the
/// cards we have: (local href, etag, changed here) → hrefs to fetch, local
/// hrefs gone from the server.
pub fn plan(
    local: &[(String, String, bool)],
    remote: &[(String, String)],
) -> (Vec<String>, Vec<String>) {
    let key = |h: &str| path_of(h);
    let remote_map: std::collections::HashMap<String, &(String, String)> =
        remote.iter().map(|r| (key(&r.0), r)).collect();
    let local_map: std::collections::HashMap<String, &(String, String, bool)> =
        local.iter().map(|l| (key(&l.0), l)).collect();
    let mut fetch = Vec::new();
    for (k, (href, etag)) in remote_map.iter().map(|(k, v)| (k, (&v.0, &v.1))) {
        match local_map.get(k) {
            None => fetch.push(href.clone()),
            Some((_, have, dirty)) if !dirty && (have != etag || etag.is_empty()) => {
                fetch.push(href.clone())
            }
            _ => {}
        }
    }
    let gone = local
        .iter()
        .filter(|(h, _, dirty)| !dirty && !remote_map.contains_key(&key(h)))
        .map(|(h, _, _)| h.clone())
        .collect();
    fetch.sort();
    (fetch, gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPFIND: &str = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav">
 <D:response><D:href>/dav/addressbooks/olena/</D:href>
  <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype><D:displayname>Home</D:displayname></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
 </D:response>
 <D:response><D:href>/dav/addressbooks/olena/default/</D:href>
  <D:propstat><D:prop><D:resourcetype><D:collection/><C:addressbook/></D:resourcetype><D:displayname>Контакти &amp; друзі</D:displayname>
   <D:current-user-privilege-set><D:privilege><D:read/></D:privilege><D:privilege><D:write/></D:privilege></D:current-user-privilege-set></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  <D:propstat><D:prop><C:addressbook-home-set/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>
 </D:response>
 <D:response><D:href>/dav/addressbooks/olena/shared/</D:href>
  <D:propstat><D:prop><D:resourcetype><D:collection/><C:addressbook/></D:resourcetype>
   <D:current-user-privilege-set><D:privilege><D:read/></D:privilege></D:current-user-privilege-set></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
 </D:response>
</D:multistatus>"#;

    #[test]
    fn reads_multistatus() {
        let r = multistatus(PROPFIND, Kind::Card);
        assert_eq!(r.len(), 3);
        assert!(!r[0].is_book && r[0].is_collection);
        assert!(r[1].is_book);
        assert_eq!(r[1].name.as_deref(), Some("Контакти & друзі"));
        assert!(!r[1].read_only);
        assert!(r[2].read_only);
        assert_eq!(r[1].home, None, "404 properties are left out");
    }

    #[test]
    fn reads_cards_and_principal() {
        let xml = r#"<multistatus xmlns="DAV:"><response><href>/p/</href><propstat><prop><current-user-principal><href>/principals/u1/</href></current-user-principal></prop><status>HTTP/1.1 200 OK</status></propstat></response>
<response><href>/b/1.vcf</href><propstat><prop><getetag>"abc"</getetag><address-data xmlns="urn:ietf:params:xml:ns:carddav"><![CDATA[BEGIN:VCARD
FN:A & B
END:VCARD]]></address-data></prop><status>HTTP/1.1 200 OK</status></propstat></response>
<response><href>/b/2.vcf</href><propstat><prop><getetag>W/"x2"</getetag><card:address-data xmlns:card="urn:ietf:params:xml:ns:carddav">BEGIN:VCARD&#13;
FN:C &lt;c&gt;&#13;
END:VCARD</card:address-data></prop><status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"#;
        let r = multistatus(xml, Kind::Card);
        assert_eq!(r[0].principal.as_deref(), Some("/principals/u1/"));
        assert_eq!(r[0].href, "/p/");
        assert_eq!(r[1].etag.as_deref(), Some("abc"));
        assert!(r[1].data.as_deref().unwrap().contains("FN:A & B"));
        assert_eq!(r[2].etag.as_deref(), Some("x2"));
        assert!(r[2].data.as_deref().unwrap().contains("FN:C <c>\r\n"));
    }

    #[test]
    fn addresses() {
        assert_eq!(
            join("https://h.example/dav/ab/", "/other/1.vcf"),
            "https://h.example/other/1.vcf"
        );
        assert_eq!(
            join("https://h.example/dav/ab/", "1.vcf"),
            "https://h.example/dav/ab/1.vcf"
        );
        assert_eq!(
            join("http://127.0.0.1:5232/a/b", "https://x.example/c"),
            "https://x.example/c"
        );
        assert_eq!(
            join("https://h.example", "/.well-known/carddav"),
            "https://h.example/.well-known/carddav"
        );
        assert_eq!(path_of("https://h.example/dav/a%20b/"), "/dav/a b");
        assert_eq!(path_of("/dav/a%20b/"), "/dav/a b");
        assert_eq!(
            new_item_url("https://h.example/ab/", "1a/2", "vcf"),
            "https://h.example/ab/1a-2.vcf"
        );
        assert_eq!(
            guess("me@FastMail.com", Kind::Card).as_deref(),
            Some("https://carddav.fastmail.com/")
        );
        assert_eq!(
            guess("me@icloud.com", Kind::Cal).as_deref(),
            Some("https://caldav.icloud.com/")
        );
    }

    #[test]
    fn reads_googles_refusals() {
        let off = r#"{"error":{"code":403,"message":"CalDAV API has not been used in project 123 before or it is disabled. Enable it by visiting https://console.developers.google.com/apis/api/caldav.googleapis.com/overview?project=123 then retry.","status":"PERMISSION_DENIED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"SERVICE_DISABLED"}]}}"#;
        let e = format!("{:#}", api_refusal(off).unwrap());
        assert!(
            e.starts_with("OAUTH_API_OFF: CalDAV API has not been used"),
            "{e}"
        );
        assert!(e.contains("caldav.googleapis.com"));
        let scope = r#"{"error":{"code":403,"message":"Request had insufficient authentication scopes.","status":"PERMISSION_DENIED","details":[{"reason":"ACCESS_TOKEN_SCOPE_INSUFFICIENT"}]}}"#;
        assert!(format!("{:#}", api_refusal(scope).unwrap()).contains("REAUTH: OAUTH_SCOPE_DAV"));
        // Google's CalDAV server says it in GData XML.
        let gdata = |code: &str, reason: &str| {
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><errors xmlns="http://schemas.google.com/g/2005"><error><domain>GData</domain><code>{code}</code><internalReason>{reason}</internalReason></error></errors>"#
            )
        };
        let off = gdata(
            "accessNotConfigured",
            "CalDAV API has not been used in project 123 before or it is disabled.",
        );
        assert!(
            format!("{:#}", api_refusal(&off).unwrap()).starts_with("OAUTH_API_OFF: CalDAV API")
        );
        assert_eq!(
            brief(&gdata("invalidCredentials", "Invalid Credentials")),
            "Invalid Credentials"
        );
        assert!(api_refusal(
            r#"{"error":{"code":403,"message":"The caller does not have permission"}}"#
        )
        .is_none());
        // A WebDAV refusal (a read-only calendar) is the caller's to read.
        assert!(api_refusal(
            r#"<?xml version="1.0"?><d:error xmlns:d="DAV:"><d:need-privileges/></d:error>"#
        )
        .is_none());
        assert_eq!(
            google_url(" olena@gmail.com ", Kind::Cal),
            "https://apidata.googleusercontent.com/caldav/v2/olena@gmail.com/user"
        );
    }

    #[test]
    fn plans_a_sync() {
        let local = vec![
            ("/b/same.vcf".to_string(), "1".to_string(), false),
            ("/b/changed.vcf".to_string(), "1".to_string(), false),
            ("/b/gone.vcf".to_string(), "1".to_string(), false),
            ("/b/mine.vcf".to_string(), "1".to_string(), true),
            ("/b/minegone.vcf".to_string(), "1".to_string(), true),
        ];
        let remote = vec![
            ("/b/same.vcf".to_string(), "1".to_string()),
            ("/b/changed.vcf".to_string(), "2".to_string()),
            ("/b/mine.vcf".to_string(), "2".to_string()),
            ("/b/new%20one.vcf".to_string(), "1".to_string()),
        ];
        let (fetch, gone) = plan(&local, &remote);
        assert_eq!(
            fetch,
            vec!["/b/changed.vcf".to_string(), "/b/new%20one.vcf".to_string()]
        );
        assert_eq!(gone, vec!["/b/gone.vcf".to_string()]);
    }
}
