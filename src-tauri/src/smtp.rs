//! Outgoing mail via SMTP (lettre).

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use lettre::address::{Address, Envelope};
use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::message::{Attachment, Mailbox, Mailboxes, MessageBuilder, MultiPart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::models::{Account, Security, ServerConfig};
use crate::oauth::Auth;

pub struct OutAttachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

pub struct Outgoing<'a> {
    pub to: &'a str,
    pub cc: &'a str,
    pub bcc: &'a str,
    pub subject: &'a str,
    pub html: &'a str,
    pub in_reply_to: Option<&'a str>,
    pub references: Option<&'a str>,
    pub attachments: Vec<OutAttachment>,
}

pub(crate) fn mailboxes(s: &str) -> Result<Vec<Mailbox>> {
    let s = s.replace(';', ",");
    if s.trim().trim_matches(',').trim().is_empty() {
        return Ok(vec![]);
    }
    let list: Mailboxes = s
        .trim()
        .trim_matches(',')
        .parse()
        .map_err(|e| anyhow!("{s}: {e}"))?;
    Ok(list.into_iter().collect())
}

fn bracket(id: &str) -> String {
    let id = id.trim();
    if id.starts_with('<') {
        id.to_string()
    } else {
        format!("<{id}>")
    }
}

async fn transport(cfg: &ServerConfig, auth: &Auth) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
    let (secret, oauth) = auth.secret().await?;
    let builder = match cfg.security {
        Security::Ssl => AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host)?,
        Security::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)?,
        Security::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&cfg.host),
    };
    let mut builder = builder
        .port(cfg.port)
        .credentials(Credentials::new(cfg.username.clone(), secret))
        .timeout(Some(Duration::from_secs(60)));
    if oauth {
        builder = builder.authentication(vec![Mechanism::Xoauth2]);
    }
    Ok(builder.build())
}

/// A ready message: what goes over the wire, and to whom. Bcc is only in the
/// envelope, never in `raw`.
pub struct Built {
    pub raw: Vec<u8>,
    pub from: String,
    pub rcpts: Vec<String>,
}

/// Why a send did not happen. `retry` means the server could not be reached
/// or asked to come back later, so the message belongs in the outbox.
pub struct SendFail {
    pub retry: bool,
    pub error: anyhow::Error,
}

impl SendFail {
    fn fatal(error: anyhow::Error) -> Self {
        Self {
            retry: false,
            error,
        }
    }
}

/// From, subject, Message-ID, threading: what a message and a draft share.
fn start(
    account: &Account,
    out: &Outgoing<'_>,
    message_id: String,
) -> Result<(Mailbox, MessageBuilder)> {
    let from = Mailbox::new(
        Some(account.display_name.clone()).filter(|n| !n.is_empty()),
        account.email.parse().context("sender address")?,
    );
    let mut b = Message::builder()
        .from(from.clone())
        .subject(out.subject)
        .message_id(Some(message_id))
        .user_agent(format!("Vistivka {}", env!("CARGO_PKG_VERSION")));
    if let Some(id) = out.in_reply_to.filter(|s| !s.trim().is_empty()) {
        b = b.in_reply_to(bracket(id));
    }
    if let Some(refs) = out.references.filter(|s| !s.trim().is_empty()) {
        let refs = refs
            .split_whitespace()
            .map(bracket)
            .collect::<Vec<_>>()
            .join(" ");
        b = b.references(refs);
    }
    Ok((from, b))
}

/// The text (HTML and its plain-text copy) and the attachments.
fn content(html: &str, attachments: Vec<OutAttachment>) -> MultiPart {
    let page = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>{html}</body></html>"
    );
    let alt = MultiPart::alternative_plain_html(crate::mailparse::html_to_text(html), page);
    if attachments.is_empty() {
        return alt;
    }
    let mut mixed = MultiPart::mixed().multipart(alt);
    for a in attachments {
        let ct = ContentType::parse(&a.content_type)
            .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
        mixed = mixed.singlepart(Attachment::new(a.name).body(a.data, ct));
    }
    mixed
}

/// A new Message-ID at the sender's domain.
pub fn new_message_id(email: &str) -> String {
    let domain = email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or("localhost");
    format!("<{}@{}>", uuid::Uuid::new_v4().simple(), domain)
}

/// What happens to a message on the way out: OpenPGP signs or encrypts its
/// content (`pgpmail::protect`), and the Autocrypt header carries the sender's key.
#[derive(Default)]
pub struct Seal {
    pub autocrypt: Option<String>,
    pub wrap: Option<Box<dyn FnOnce(MultiPart) -> Result<MultiPart> + Send>>,
}

/// Assemble the RFC 5322 message.
pub fn build_sealed(account: &Account, out: Outgoing<'_>, seal: Seal) -> Result<Built> {
    let (_, mut b) = start(account, &out, new_message_id(&account.email))?;
    let to = mailboxes(out.to)?;
    let cc = mailboxes(out.cc)?;
    let bcc = mailboxes(out.bcc)?;
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        bail!("no recipients");
    }
    for m in to {
        b = b.to(m);
    }
    for m in cc {
        b = b.cc(m);
    }
    for m in bcc {
        b = b.bcc(m);
    }
    if let Some(v) = seal.autocrypt {
        b = b.raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("Autocrypt"),
            v,
        ));
    }
    let mut body = content(out.html, out.attachments);
    if let Some(wrap) = seal.wrap {
        body = wrap(body)?;
    }
    let email = b.multipart(body)?;
    let env = email.envelope();
    Ok(Built {
        raw: email.formatted(),
        from: env.from().map(|a| a.to_string()).unwrap_or_default(),
        rcpts: env.to().iter().map(|a| a.to_string()).collect(),
    })
}

/// An answer to an invitation (iTIP, RFC 6047): a short text and the
/// calendar part with its METHOD, which calendar programs act on.
pub fn build_calendar(
    account: &Account,
    to: &Mailbox,
    subject: &str,
    text: &str,
    ics: String,
    method: &str,
) -> Result<Built> {
    let out = Outgoing {
        to: "",
        cc: "",
        bcc: "",
        subject,
        html: "",
        in_reply_to: None,
        references: None,
        attachments: vec![],
    };
    let (_, b) = start(account, &out, new_message_id(&account.email))?;
    let cal = ContentType::parse(&format!("text/calendar; charset=utf-8; method={method}"))
        .map_err(|e| anyhow!("{e}"))?;
    let body = MultiPart::alternative()
        .singlepart(lettre::message::SinglePart::plain(text.to_string()))
        .singlepart(lettre::message::SinglePart::builder().header(cal).body(ics));
    let email = b.to(to.clone()).multipart(body)?;
    let env = email.envelope();
    Ok(Built {
        raw: email.formatted(),
        from: env.from().map(|a| a.to_string()).unwrap_or_default(),
        rcpts: env.to().iter().map(|a| a.to_string()).collect(),
    })
}

/// A draft for the Drafts folder: recipients may be missing or half typed, Bcc is
/// kept, and the Message-ID stays the same, so a newer version replaces it.
pub fn build_draft(account: &Account, out: Outgoing<'_>, message_id: &str) -> Result<Vec<u8>> {
    let (from, mut b) = start(account, &out, bracket(message_id))?;
    b = b.keep_bcc();
    for (name, text) in [("To", out.to), ("Cc", out.cc), ("Bcc", out.bcc)] {
        let text = text.trim().trim_end_matches([',', ';']).trim();
        if text.is_empty() {
            continue;
        }
        match mailboxes(text) {
            Ok(list) => {
                for m in list {
                    b = match name {
                        "To" => b.to(m),
                        "Cc" => b.cc(m),
                        _ => b.bcc(m),
                    };
                }
            }
            // Still being typed: kept as it is.
            Err(_) => {
                let header = match name {
                    "To" => HeaderName::new_from_ascii_str("To"),
                    "Cc" => HeaderName::new_from_ascii_str("Cc"),
                    _ => HeaderName::new_from_ascii_str("Bcc"),
                };
                b = b.raw_header(HeaderValue::new(header, text.to_string()));
            }
        }
    }
    // Never sent: the envelope only has to exist.
    let me: Address = from.email.clone();
    b = b.envelope(Envelope::new(Some(me.clone()), vec![me]).map_err(|e| anyhow!("{e}"))?);
    let email = b.multipart(content(out.html, out.attachments))?;
    Ok(email.formatted())
}

pub async fn send(cfg: &ServerConfig, auth: &Auth, msg: &Built) -> Result<(), SendFail> {
    let from = msg
        .from
        .parse::<Address>()
        .map_err(|e| SendFail::fatal(anyhow!("sender address: {e}")))?;
    let rcpts = msg
        .rcpts
        .iter()
        .map(|r| {
            r.parse::<Address>()
                .map_err(|e| SendFail::fatal(anyhow!("{r}: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let envelope =
        Envelope::new(Some(from), rcpts).map_err(|e| SendFail::fatal(anyhow!("envelope: {e}")))?;
    let t = match transport(cfg, auth).await {
        Ok(t) => t,
        // No token without a network; a refused sign-in is for the user.
        Err(e) => {
            let retry = !format!("{e:#}").contains(crate::oauth::REAUTH);
            return Err(SendFail { retry, error: e });
        }
    };
    if let Err(e) = t.send_raw(&envelope, &msg.raw).await {
        // Network, connection and 4xx are worth another try; a 5xx, a refused
        // sign-in or a TLS problem are not.
        let retry = e.is_transient()
            || e.is_timeout()
            || !(e.is_permanent() || e.is_response() || e.is_client() || e.is_tls());
        let error = smtp_error(e, auth).await;
        let retry = retry && !format!("{error:#}").contains(crate::oauth::REAUTH);
        return Err(SendFail { retry, error });
    }
    Ok(())
}

pub async fn test(cfg: &ServerConfig, auth: &Auth) -> Result<()> {
    if cfg.host.trim().is_empty() {
        bail!("SMTP server is empty");
    }
    let ok = match transport(cfg, auth).await?.test_connection().await {
        Ok(ok) => ok,
        Err(e) => return Err(smtp_error(e, auth).await),
    };
    if !ok {
        bail!("SMTP server did not accept the connection");
    }
    Ok(())
}

/// With XOAUTH2 a refused token comes back as a server challenge, which lettre
/// reports as "This mechanism does not expect a challenge": say what it means.
async fn smtp_error(e: lettre::transport::smtp::Error, auth: &Auth) -> anyhow::Error {
    let text = e.to_string();
    if let Auth::OAuth(src) = auth {
        if text.contains("challenge") || text.contains("535") {
            src.invalidate().await;
            return anyhow!(
                "{}: SMTP sign-in (OAuth) was rejected: {text}",
                crate::oauth::REAUTH
            );
        }
    }
    anyhow!("SMTP: {text}")
}

/// Very small extension → MIME map for attachments picked from disk.
pub fn guess_mime(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "ics" => "text/calendar",
        "eml" => "message/rfc822",
        _ => "application/octet-stream",
    }
}
