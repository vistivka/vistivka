//! IMAP connections. Each account gets two connections: `bg` for background
//! sync and `fg` for user actions, so opening a message never waits for a
//! long sync to finish.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use async_imap::types::{Fetch, Flag, NameAttribute};
use async_imap::Client;
use futures::TryStreamExt;

use crate::models::{Security, ServerConfig};
use crate::net::{self, BoxStream};
use crate::oauth::{self, Auth};

pub type Session = async_imap::Session<BoxStream>;

/// Header-only fetch: the selected header fields plus the first 3 KB of the
/// body, enough for mail-parser to produce subject/from/date and a preview.
const HEADER_FETCH: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE \
BODY.PEEK[HEADER.FIELDS (FROM TO CC REPLY-TO SUBJECT DATE MESSAGE-ID IN-REPLY-TO REFERENCES CONTENT-TYPE CONTENT-TRANSFER-ENCODING)] \
BODY.PEEK[TEXT]<0.3072>)";

pub const OP_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, PartialEq)]
pub struct Creds {
    pub cfg: ServerConfig,
    pub auth: Auth,
}

/// SASL XOAUTH2: send the token string, then an empty reply to the error
/// challenge a server sends when it rejects the token.
struct XOAuth2(Option<String>);

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;
    fn process(&mut self, _challenge: &[u8]) -> String {
        self.0.take().unwrap_or_default()
    }
}

pub async fn connect(cfg: &ServerConfig, auth: &Auth) -> Result<Session> {
    // Get the token first: if the sign-in was revoked there is no point connecting.
    let token = match auth {
        Auth::OAuth(src) => Some(src.access_token().await?),
        Auth::Password(_) => None,
    };
    let tcp = net::connect_tcp(&cfg.host, cfg.port).await?;
    let client: Client<BoxStream> = match cfg.security {
        Security::Ssl => {
            let tls = net::tls_wrap(&cfg.host, tcp).await?;
            let mut c = Client::new(Box::new(tls) as BoxStream);
            read_greeting(&mut c).await?;
            c
        }
        Security::Starttls => {
            let mut c = Client::new(tcp);
            read_greeting(&mut c).await?;
            c.run_command_and_check_ok("STARTTLS", None)
                .await
                .context("STARTTLS")?;
            let tcp = c.into_inner();
            let tls = net::tls_wrap(&cfg.host, tcp).await?;
            Client::new(Box::new(tls) as BoxStream)
        }
        Security::None => {
            let mut c = Client::new(Box::new(tcp) as BoxStream);
            read_greeting(&mut c).await?;
            c
        }
    };
    let login = async {
        match (auth, token) {
            (Auth::OAuth(src), Some(token)) => {
                let r = client
                    .authenticate(
                        "XOAUTH2",
                        XOAuth2(Some(oauth::xoauth2(&cfg.username, &token))),
                    )
                    .await;
                if r.is_err() {
                    src.invalidate().await;
                }
                // A rejected token is fixed by signing in again (revoked, or no mail permission).
                r.map_err(|(e, _)| anyhow!("{}: IMAP sign-in (OAuth) failed: {e}", oauth::REAUTH))
            }
            (Auth::Password(pw), _) => client
                .login(&cfg.username, pw)
                .await
                .map_err(|(e, _)| anyhow!("IMAP login failed: {e}")),
            (Auth::OAuth(_), None) => unreachable!(),
        }
    };
    tokio::time::timeout(net::CONNECT_TIMEOUT, login)
        .await
        .map_err(|_| anyhow!("IMAP login timed out"))?
}

async fn read_greeting<T>(c: &mut Client<T>) -> Result<()>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + std::fmt::Debug + Send,
{
    tokio::time::timeout(net::CONNECT_TIMEOUT, c.read_response())
        .await
        .map_err(|_| anyhow!("IMAP server did not greet"))??
        .ok_or_else(|| anyhow!("IMAP connection closed"))?;
    Ok(())
}

pub struct RawFolder {
    pub path: String,
    pub delimiter: Option<String>,
    pub noselect: bool,
    pub role: Option<&'static str>,
}

pub struct HeaderFetch {
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub deleted: bool,
    pub internal_date: Option<i64>,
    pub size: u32,
    pub header: Vec<u8>,
    pub text: Vec<u8>,
}

pub struct SelectInfo {
    pub exists: u32,
    pub uid_validity: Option<u32>,
    pub uid_next: Option<u32>,
}

fn flags_of(f: &Fetch) -> (bool, bool, bool, bool) {
    let (mut seen, mut flagged, mut answered, mut deleted) = (false, false, false, false);
    for flag in f.flags() {
        match flag {
            Flag::Seen => seen = true,
            Flag::Flagged => flagged = true,
            Flag::Answered => answered = true,
            Flag::Deleted => deleted = true,
            _ => {}
        }
    }
    (seen, flagged, answered, deleted)
}

#[derive(Default, Clone, Copy)]
struct Caps {
    mv: bool,
    uidplus: bool,
    /// Literals without waiting for "+" (LITERAL+ / LITERAL-): words in any
    /// language go to SEARCH as they are.
    literal: bool,
    /// Gmail: X-GM-RAW searches with Gmail's own syntax.
    gmail: bool,
}

pub struct Conn {
    creds: Arc<Creds>,
    session: Option<Session>,
    selected: Option<String>,
    last_used: Instant,
    caps: Caps,
}

/// A message as it is on the server, with its state (for export).
pub struct FullFetch {
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub internal_date: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub body: Vec<u8>,
}

impl Conn {
    fn new(creds: Arc<Creds>) -> Self {
        Self {
            creds,
            session: None,
            selected: None,
            last_used: Instant::now(),
            caps: Caps::default(),
        }
    }

    /// A connection of its own, outside the pool: a long import or export
    /// must not hold up opening messages or the sync.
    pub fn standalone(cfg: &ServerConfig, auth: Auth) -> Self {
        Self::new(Arc::new(Creds {
            cfg: cfg.clone(),
            auth,
        }))
    }

    /// (uid, size) of every message in the folder.
    pub async fn fetch_sizes(&mut self, path: &str) -> Result<Vec<(u32, u32)>> {
        let info = self.select(path).await?;
        if info.exists == 0 {
            return Ok(Vec::new());
        }
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .uid_fetch("1:*", "(UID RFC822.SIZE)")
            .await?
            .try_collect()
            .await?;
        let mut v: Vec<(u32, u32)> = fetches
            .iter()
            .filter_map(|f| Some((f.uid?, f.size.unwrap_or(0))))
            .collect();
        v.sort_unstable();
        Ok(v)
    }

    /// Whole messages with their flags and dates (deleted ones left out).
    pub async fn fetch_bodies(&mut self, path: &str, set: &str) -> Result<Vec<FullFetch>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .uid_fetch(set, "(UID FLAGS INTERNALDATE BODY.PEEK[])")
            .await?
            .try_collect()
            .await?;
        let mut v: Vec<FullFetch> = fetches
            .iter()
            .filter_map(|f| {
                let (seen, flagged, answered, deleted) = flags_of(f);
                if deleted {
                    return None;
                }
                Some(FullFetch {
                    uid: f.uid?,
                    seen,
                    flagged,
                    answered,
                    internal_date: f.internal_date(),
                    body: f.body()?.to_vec(),
                })
            })
            .collect();
        v.sort_by_key(|f| f.uid);
        Ok(v)
    }

    /// Message-IDs (lowercase, no brackets) of the messages in the folder,
    /// so an import skips what is already there.
    pub async fn message_ids(&mut self, path: &str) -> Result<std::collections::HashSet<String>> {
        let info = self.select(path).await?;
        if info.exists == 0 {
            return Ok(Default::default());
        }
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .fetch("1:*", "(BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])")
            .await?
            .try_collect()
            .await?;
        Ok(fetches
            .iter()
            .filter_map(|f| f.header().and_then(crate::mbox::message_id))
            .collect())
    }

    /// APPEND with the date the message was received (`"10-Dec-2026 14:00:00 +0200"`).
    pub async fn append_at(
        &mut self,
        mailbox: &str,
        flags: &str,
        date: Option<&str>,
        content: &[u8],
    ) -> Result<()> {
        let s = self.ensure().await?;
        s.append(mailbox, Some(flags), date, content)
            .await
            .with_context(|| format!("APPEND {mailbox}"))?;
        Ok(())
    }

    /// Drop the connection; the next call reconnects.
    pub fn reset(&mut self) {
        self.session = None;
        self.selected = None;
    }

    async fn ensure(&mut self) -> Result<&mut Session> {
        if let Some(s) = self.session.as_mut() {
            if self.last_used.elapsed() > Duration::from_secs(60) {
                let alive = matches!(
                    tokio::time::timeout(Duration::from_secs(10), s.noop()).await,
                    Ok(Ok(()))
                );
                if !alive {
                    self.reset();
                }
            }
        }
        if self.session.is_none() {
            let mut s = connect(&self.creds.cfg, &self.creds.auth).await?;
            if let Ok(caps) = s.capabilities().await {
                self.caps = Caps {
                    mv: caps.has_str("MOVE"),
                    uidplus: caps.has_str("UIDPLUS"),
                    literal: caps.has_str("LITERAL+") || caps.has_str("LITERAL-"),
                    gmail: caps.has_str("X-GM-EXT-1"),
                };
            }
            self.session = Some(s);
            self.selected = None;
        }
        self.last_used = Instant::now();
        Ok(self.session.as_mut().expect("session"))
    }

    pub async fn select(&mut self, path: &str) -> Result<SelectInfo> {
        let s = self.ensure().await?;
        let mb = s
            .select(path)
            .await
            .with_context(|| format!("SELECT {path}"))?;
        self.selected = Some(path.to_string());
        Ok(SelectInfo {
            exists: mb.exists,
            uid_validity: mb.uid_validity,
            uid_next: mb.uid_next,
        })
    }

    async fn ensure_selected(&mut self, path: &str) -> Result<&mut Session> {
        if self.selected.as_deref() != Some(path) || self.session.is_none() {
            self.select(path).await?;
        }
        self.ensure().await
    }

    pub async fn list_folders(&mut self) -> Result<Vec<RawFolder>> {
        let s = self.ensure().await?;
        let names: Vec<_> = s.list(Some(""), Some("*")).await?.try_collect().await?;
        Ok(names
            .iter()
            .map(|n| {
                let mut noselect = false;
                let mut role = None;
                for a in n.attributes() {
                    match a {
                        NameAttribute::NoSelect => noselect = true,
                        NameAttribute::All => role = Some("all"),
                        NameAttribute::Archive => role = Some("archive"),
                        NameAttribute::Drafts => role = Some("drafts"),
                        NameAttribute::Flagged => role = Some("flagged"),
                        NameAttribute::Junk => role = Some("junk"),
                        NameAttribute::Sent => role = Some("sent"),
                        NameAttribute::Trash => role = Some("trash"),
                        NameAttribute::Extension(e) => {
                            let e = e.to_ascii_lowercase();
                            if e == "\\noselect" || e == "\\nonexistent" {
                                noselect = true;
                            } else if e == "\\important" {
                                role = role.or(Some("important"));
                            }
                        }
                        _ => {}
                    }
                }
                if n.name().eq_ignore_ascii_case("INBOX") {
                    role = Some("inbox");
                }
                RawFolder {
                    path: n.name().to_string(),
                    delimiter: n.delimiter().map(str::to_string),
                    noselect,
                    role,
                }
            })
            .collect())
    }

    /// (total, unseen)
    pub async fn status(&mut self, path: &str) -> Result<(u32, u32)> {
        let s = self.ensure().await?;
        let mb = s.status(path, "(MESSAGES UNSEEN)").await?;
        Ok((mb.exists, mb.unseen.unwrap_or(0)))
    }

    pub async fn uid_search(&mut self, path: &str, query: &str) -> Result<Vec<u32>> {
        let s = self.ensure_selected(path).await?;
        let mut uids: Vec<u32> = s.uid_search(query).await?.into_iter().collect();
        uids.sort_unstable();
        Ok(uids)
    }

    /// Whether the server is Gmail (connects if needed).
    pub async fn is_gmail(&mut self) -> Result<bool> {
        self.ensure().await?;
        Ok(self.caps.gmail)
    }

    /// UIDs of the messages in the folder with this Message-ID.
    pub async fn by_message_id(&mut self, path: &str, message_id: &str) -> Result<Vec<u32>> {
        let id = message_id.trim();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_graphic()) {
            return Ok(vec![]);
        }
        self.uid_search(path, &format!("HEADER Message-ID {}", quoted(id)))
            .await
    }

    /// Messages with every word somewhere in them (headers or text); on Gmail,
    /// `query` in Gmail's own syntax over the folder (`from:`, `has:attachment`…).
    pub async fn search_text(&mut self, path: &str, query: &str) -> Result<Vec<u32>> {
        self.ensure().await?;
        let caps = self.caps;
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let ascii = query.is_ascii();
        let charset = if ascii { "" } else { "CHARSET UTF-8 " };
        let criteria = if caps.gmail {
            format!("{charset}X-GM-RAW {}", astring(query.trim(), caps.literal))
        } else {
            let parts: Vec<String> = words
                .iter()
                .map(|w| format!("TEXT {}", astring(w, caps.literal)))
                .collect();
            format!("{charset}{}", parts.join(" "))
        };
        match self.uid_search(path, &criteria).await {
            // A server that takes no literal here gets the words quoted.
            Err(e) if caps.literal && !ascii => {
                log::info!("search with literals: {e:#}; quoted");
                self.reset();
                let criteria = if caps.gmail {
                    format!("{charset}X-GM-RAW {}", quoted(query.trim()))
                } else {
                    let parts: Vec<String> = words
                        .iter()
                        .map(|w| format!("TEXT {}", quoted(w)))
                        .collect();
                    format!("{charset}{}", parts.join(" "))
                };
                self.uid_search(path, &criteria).await
            }
            r => r,
        }
    }

    pub async fn count_unseen(&mut self, path: &str) -> Result<u32> {
        let s = self.ensure_selected(path).await?;
        Ok(s.search("UNSEEN").await?.len() as u32)
    }

    pub async fn fetch_headers(
        &mut self,
        path: &str,
        set: &str,
        by_uid: bool,
    ) -> Result<Vec<HeaderFetch>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = if by_uid {
            s.uid_fetch(set, HEADER_FETCH).await?.try_collect().await?
        } else {
            s.fetch(set, HEADER_FETCH).await?.try_collect().await?
        };
        Ok(fetches
            .iter()
            .filter_map(|f| {
                let (seen, flagged, answered, deleted) = flags_of(f);
                Some(HeaderFetch {
                    uid: f.uid?,
                    seen,
                    flagged,
                    answered,
                    deleted,
                    internal_date: f.internal_date().map(|d| d.timestamp_millis()),
                    size: f.size.unwrap_or(0),
                    header: f.header().map(<[u8]>::to_vec).unwrap_or_default(),
                    text: f.text().map(<[u8]>::to_vec).unwrap_or_default(),
                })
            })
            .collect())
    }

    /// (uid, seen, flagged, answered) for every non-deleted message in `set`.
    pub async fn fetch_flags(
        &mut self,
        path: &str,
        set: &str,
    ) -> Result<Vec<(u32, bool, bool, bool)>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s.uid_fetch(set, "(UID FLAGS)").await?.try_collect().await?;
        Ok(fetches
            .iter()
            .filter_map(|f| {
                let (seen, flagged, answered, deleted) = flags_of(f);
                (!deleted).then_some((f.uid?, seen, flagged, answered))
            })
            .collect())
    }

    pub async fn fetch_full(&mut self, path: &str, uid: u32) -> Result<Vec<u8>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .uid_fetch(uid.to_string(), "(UID BODY.PEEK[])")
            .await?
            .try_collect()
            .await?;
        fetches
            .iter()
            .find(|f| f.uid == Some(uid))
            .and_then(|f| f.body().map(<[u8]>::to_vec))
            .ok_or_else(|| anyhow!("message no longer exists on the server"))
    }

    /// The files attached to each message in `set`, from the server's
    /// BODYSTRUCTURE: names and sizes, without downloading the messages.
    pub async fn fetch_files(
        &mut self,
        path: &str,
        set: &str,
    ) -> Result<Vec<(u32, Vec<crate::files::Part>)>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .uid_fetch(set, "(UID BODYSTRUCTURE)")
            .await?
            .try_collect()
            .await?;
        Ok(fetches
            .iter()
            .filter_map(|f| Some((f.uid?, crate::files::parts(f.bodystructure()?))))
            .collect())
    }

    /// The message's header block only.
    pub async fn fetch_header(&mut self, path: &str, uid: u32) -> Result<Vec<u8>> {
        let s = self.ensure_selected(path).await?;
        let fetches: Vec<Fetch> = s
            .uid_fetch(uid.to_string(), "(UID BODY.PEEK[HEADER])")
            .await?
            .try_collect()
            .await?;
        fetches
            .iter()
            .find(|f| f.uid == Some(uid))
            .and_then(|f| f.header().map(<[u8]>::to_vec))
            .ok_or_else(|| anyhow!("message no longer exists on the server"))
    }

    pub async fn store(&mut self, path: &str, uids: &str, query: &str) -> Result<()> {
        let s = self.ensure_selected(path).await?;
        let _: Vec<Fetch> = s.uid_store(uids, query).await?.try_collect().await?;
        Ok(())
    }

    pub async fn move_uids(&mut self, path: &str, uids: &str, dest: &str) -> Result<()> {
        let caps = self.caps;
        let s = self.ensure_selected(path).await?;
        if caps.mv {
            s.uid_mv(uids, dest)
                .await
                .with_context(|| format!("MOVE → {dest}"))?;
            return Ok(());
        }
        s.uid_copy(uids, dest)
            .await
            .with_context(|| format!("COPY → {dest}"))?;
        self.delete_uids(path, uids).await
    }

    /// Copy only: from Gmail's "All Mail" a move would take the letter out of
    /// the mailbox altogether, a copy gives it the other folder's label.
    pub async fn copy_uids(&mut self, path: &str, uids: &str, dest: &str) -> Result<()> {
        let s = self.ensure_selected(path).await?;
        s.uid_copy(uids, dest)
            .await
            .with_context(|| format!("COPY → {dest}"))?;
        Ok(())
    }

    /// Permanently remove messages.
    pub async fn delete_uids(&mut self, path: &str, uids: &str) -> Result<()> {
        let caps = self.caps;
        let s = self.ensure_selected(path).await?;
        let _: Vec<Fetch> = s
            .uid_store(uids, "+FLAGS.SILENT (\\Deleted)")
            .await?
            .try_collect()
            .await?;
        if caps.uidplus {
            let _: Vec<_> = s.uid_expunge(uids).await?.try_collect().await?;
        } else {
            let _: Vec<_> = s.expunge().await?.try_collect().await?;
        }
        Ok(())
    }

    pub async fn append(&mut self, mailbox: &str, flags: &str, content: &[u8]) -> Result<()> {
        let s = self.ensure().await?;
        s.append(mailbox, Some(flags), None, content)
            .await
            .with_context(|| format!("APPEND {mailbox}"))?;
        Ok(())
    }

    pub async fn create(&mut self, mailbox: &str) -> Result<()> {
        let s = self.ensure().await?;
        s.create(mailbox).await?;
        Ok(())
    }

    /// Check credentials and connectivity.
    pub async fn test(cfg: &ServerConfig, auth: &Auth) -> Result<()> {
        if cfg.host.trim().is_empty() {
            bail!("IMAP server is empty");
        }
        let mut s = connect(cfg, auth).await?;
        s.select("INBOX").await.context("SELECT INBOX")?;
        let _ = s.logout().await;
        Ok(())
    }
}

/// Run an operation on a connection with a timeout; drop the connection on
/// failure so the next operation starts from a fresh one.
#[macro_export]
macro_rules! imap_op {
    ($conn:expr, $op:expr) => {{
        let r: anyhow::Result<_> = match tokio::time::timeout($crate::imap::OP_TIMEOUT, $op).await {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("IMAP operation timed out")),
        };
        if r.is_err() {
            $conn.reset();
        }
        r
    }};
}

pub struct AccountConns {
    pub fg: tokio::sync::Mutex<Conn>,
    pub bg: tokio::sync::Mutex<Conn>,
    creds: Arc<Creds>,
}

#[derive(Default)]
pub struct Pool {
    map: Mutex<HashMap<String, Arc<AccountConns>>>,
}

impl Pool {
    pub fn get(&self, account_id: &str, cfg: &ServerConfig, auth: Auth) -> Arc<AccountConns> {
        let creds = Creds {
            cfg: cfg.clone(),
            auth,
        };
        let mut map = self.map.lock().unwrap();
        if let Some(c) = map.get(account_id) {
            if *c.creds == creds {
                return c.clone();
            }
        }
        let creds = Arc::new(creds);
        let conns = Arc::new(AccountConns {
            fg: tokio::sync::Mutex::new(Conn::new(creds.clone())),
            bg: tokio::sync::Mutex::new(Conn::new(creds.clone())),
            creds,
        });
        map.insert(account_id.to_string(), conns.clone());
        conns
    }

    pub fn remove(&self, account_id: &str) {
        self.map.lock().unwrap().remove(account_id);
    }
}

/// Compress a list of UIDs into an IMAP sequence set ("1:5,9,12:14").
/// An IMAP quoted string.
pub fn quoted(s: &str) -> String {
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A search word: quoted when it is plain ASCII, otherwise a literal sent at once
/// (`{n+}`) when the server allows it (UTF-8 in a quoted string is not standard).
pub fn astring(s: &str, literal: bool) -> String {
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if clean.is_ascii() || !literal {
        quoted(&clean)
    } else {
        format!("{{{}+}}\r\n{clean}", clean.len())
    }
}

pub fn uid_set(uids: &[u32]) -> String {
    let mut v = uids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out = String::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut end = start;
        while i + 1 < v.len() && v[i + 1] == end + 1 {
            i += 1;
            end = v[i];
        }
        if !out.is_empty() {
            out.push(',');
        }
        if start == end {
            out.push_str(&start.to_string());
        } else {
            out.push_str(&format!("{start}:{end}"));
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn uid_set_compresses() {
        assert_eq!(
            super::uid_set(&[5, 1, 2, 3, 9, 12, 13, 14]),
            "1:3,5,9,12:14"
        );
        assert_eq!(super::uid_set(&[7]), "7");
    }
}
