//! Turning raw IMAP data into cache rows and renderable bodies.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use base64::Engine;
use mail_parser::{AddressList, MessageParser};
use regex::Regex;

use crate::db::{Body, NewMessage};
use crate::imap::HeaderFetch;
use crate::models::{Addr, AttachmentInfo};

const MAX_INLINE_IMAGE: usize = 8 * 1024 * 1024;

fn addrs(list: Option<AddressList<'_>>) -> Vec<Addr> {
    list.map(|l| {
        l.mailboxes()
            .filter_map(|m| {
                let address = m.address()?.trim().to_string();
                Some(Addr {
                    name: m.name().unwrap_or("").trim().to_string(),
                    address,
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Remove invisible filler characters newsletters put into previews.
/// A preview without OpenPGP armour: a clear-signed text keeps its text, an
/// encrypted block or a signature is left out.
fn without_armour(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("-----BEGIN PGP ") {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let (mut hidden, mut head) = (false, false);
    for line in s.lines() {
        let l = line.trim();
        if l == "-----BEGIN PGP SIGNED MESSAGE-----" {
            head = true;
        } else if head {
            // "Hash: …" lines up to the empty line that ends them.
            head = !l.is_empty();
        } else if l.starts_with("-----BEGIN PGP ") {
            hidden = true;
        } else if l.starts_with("-----END PGP ") {
            hidden = false;
        } else if !hidden {
            out.push_str(line.strip_prefix("- ").unwrap_or(line));
            out.push('\n');
        }
    }
    out.into()
}

fn clean_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars * 4));
    let mut last_space = true;
    for ch in s.chars() {
        if matches!(
            ch,
            '\u{200B}'
                ..='\u{200F}' | '\u{034F}' | '\u{00AD}' | '\u{FEFF}' | '\u{2060}' | '\u{180E}'
        ) {
            continue;
        }
        if ch.is_whitespace() || ch == '\u{00A0}' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        out.push(ch);
        last_space = false;
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

pub fn parse_header_fetch(h: &HeaderFetch) -> NewMessage {
    let mut raw = h.header.clone();
    if !raw.ends_with(b"\r\n\r\n") && !raw.ends_with(b"\n\n") {
        raw.extend_from_slice(b"\r\n");
    }
    raw.extend_from_slice(&h.text);

    let parsed = MessageParser::default().parse(&raw[..]);
    let Some(msg) = parsed else {
        return NewMessage {
            uid: h.uid,
            message_id: String::new(),
            in_reply_to: String::new(),
            references: String::new(),
            subject: String::new(),
            from: Addr::default(),
            to: vec![],
            cc: vec![],
            date: h.internal_date.unwrap_or(0),
            seen: h.seen,
            flagged: h.flagged,
            answered: h.answered,
            has_attachments: false,
            preview: String::new(),
            size: h.size,
        };
    };

    let header_date = msg
        .date()
        .filter(|d| d.is_valid())
        .map(|d| d.to_timestamp() * 1000);
    let now = chrono::Utc::now().timestamp_millis();
    // Prefer the server's arrival time when the Date header is missing or absurd.
    let date = match (header_date, h.internal_date) {
        (Some(d), _) if d > 0 && d < now + 86_400_000 => d,
        (_, Some(i)) => i,
        (Some(d), None) => d,
        (None, None) => 0,
    };
    let mixed = msg
        .content_type()
        .map(|ct| {
            ct.ctype().eq_ignore_ascii_case("multipart")
                && ct
                    .subtype()
                    .is_some_and(|s| s.eq_ignore_ascii_case("mixed"))
        })
        .unwrap_or(false);

    NewMessage {
        uid: h.uid,
        message_id: msg.message_id().unwrap_or("").to_string(),
        in_reply_to: msg
            .in_reply_to()
            .and_then(|l| l.first().map(str::to_string))
            .unwrap_or_default(),
        references: msg
            .references()
            .map(|l| l.iter().collect::<Vec<_>>().join(" "))
            .unwrap_or_default(),
        subject: msg.subject().unwrap_or("").trim().to_string(),
        from: addrs(msg.from()).into_iter().next().unwrap_or_default(),
        to: addrs(msg.to()),
        cc: addrs(msg.cc()),
        date,
        seen: h.seen,
        flagged: h.flagged,
        answered: h.answered,
        // A signature file is no attachment; an encrypted letter's are not known
        // until it is opened (and then are not kept).
        has_attachments: !msg.parts().any(|p| part_ctype(&p) == "multipart/encrypted")
            && (mixed
                || msg.attachments().any(|a| {
                    !matches!(
                        part_ctype(&a).as_str(),
                        "application/pgp-signature" | "application/pgp-encrypted"
                    )
                })),
        preview: msg
            .body_preview(600)
            .map(|p| clean_preview(&without_armour(&p), 220))
            .unwrap_or_default(),
        size: h.size,
    }
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("regex"))
}

fn remote_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r#"(?i)(?:\bsrc|\bbackground|\bsrcset|\bposter)\s*=\s*["']?\s*(?:https?:)?//|url\(\s*["']?\s*(?:https?:)?//|<link[^>]+href\s*=\s*["']?\s*(?:https?:)?//"#,
    )
}

fn sanitize_html(html: &str) -> String {
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static META: OnceLock<Regex> = OnceLock::new();
    static BASE: OnceLock<Regex> = OnceLock::new();
    let s = re(&SCRIPT, r"(?is)<script\b.*?</script\s*>").replace_all(html, "");
    let s = re(
        &META,
        r#"(?is)<meta[^>]+http-equiv\s*=\s*["']?\s*refresh[^>]*>"#,
    )
    .replace_all(&s, "");
    let s = re(&BASE, r"(?is)<base\b[^>]*>").replace_all(&s, "");
    s.into_owned()
}

fn inline_cids(html: &str, cids: &HashMap<String, String>, used: &mut HashSet<String>) -> String {
    static CID: OnceLock<Regex> = OnceLock::new();
    re(&CID, r#"(?i)cid:([^"'\s>)]+)"#)
        .replace_all(html, |caps: &regex::Captures| {
            let key = caps[1]
                .trim_matches(|c| c == '<' || c == '>')
                .to_ascii_lowercase();
            match cids.get(&key) {
                Some(uri) => {
                    used.insert(key);
                    uri.clone()
                }
                None => caps[0].to_string(),
            }
        })
        .into_owned()
}

fn ext_for(ctype: &str) -> &'static str {
    match ctype {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/gif" => ".gif",
        "application/pdf" => ".pdf",
        "message/rfc822" => ".eml",
        "text/calendar" => ".ics",
        "text/plain" => ".txt",
        _ => "",
    }
}

fn part_ctype(p: &mail_parser::MessagePart<'_>) -> String {
    p.content_type()
        .map(|ct| match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub),
            None => ct.ctype().to_string(),
        })
        .unwrap_or_else(|| "application/octet-stream".into())
        .to_ascii_lowercase()
}

pub struct FullMessage {
    pub body: Body,
    pub has_attachments: bool,
}

pub fn parse_full(raw: &[u8]) -> Result<FullMessage> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| anyhow!("cannot parse message"))?;

    // Inline images referenced from HTML via cid:
    let mut cids: HashMap<String, String> = HashMap::new();
    for part in msg
        .attachments()
        .chain(msg.other_parts())
        .chain(msg.html_body())
    {
        let Some(cid) = part.content_id() else {
            continue;
        };
        let ctype = part_ctype(&part);
        if !ctype.starts_with("image/") || part.decoded_len() > MAX_INLINE_IMAGE {
            continue;
        }
        let data = base64::engine::general_purpose::STANDARD.encode(part.decoded());
        cids.insert(
            cid.trim_matches(|c| c == '<' || c == '>')
                .to_ascii_lowercase(),
            format!("data:{ctype};base64,{data}"),
        );
    }

    let pgp = pgp_kind(&msg);
    // An encrypted letter's text is only shown decrypted, never cached.
    let sealed = pgp == "encrypted";
    let has_real_html = !sealed && msg.html_body().any(|p| p.is_content_type("text", "html"));
    let mut used = HashSet::new();
    let html = if has_real_html {
        let joined: String = msg.html_bodies().collect::<Vec<_>>().join("\n");
        Some(inline_cids(&sanitize_html(&joined), &cids, &mut used))
    } else {
        None
    };
    let text = if !sealed && msg.text_body().len() > 0 {
        Some(msg.text_bodies().collect::<Vec<_>>().join("\n"))
    } else {
        None
    };

    let mut attachments = Vec::new();
    for (index, part) in msg.attachments().enumerate() {
        if let Some(cid) = part.content_id() {
            if used.contains(
                &cid.trim_matches(|c| c == '<' || c == '>')
                    .to_ascii_lowercase(),
            ) {
                continue;
            }
        }
        let content_type = part_ctype(&part);
        // PGP's own parts: the signature, the encrypted body and its label.
        if matches!(
            content_type.as_str(),
            "application/pgp-signature" | "application/pgp-encrypted"
        ) || (sealed
            && part
                .parent()
                .is_some_and(|p| part_ctype(&p) == "multipart/encrypted"))
        {
            continue;
        }
        let filename = part
            .attachment_name()
            .map(str::to_string)
            .or_else(|| {
                part.nested()
                    .and_then(|n| n.subject().map(|s| format!("{s}.eml")))
            })
            .unwrap_or_else(|| format!("attachment-{}{}", index + 1, ext_for(&content_type)));
        attachments.push(AttachmentInfo {
            index,
            filename,
            content_type,
            size: part.decoded_len(),
        });
    }

    let has_remote = html.as_deref().is_some_and(|h| remote_re().is_match(h));
    let invite = msg.parts().any(|p| is_calendar(&part_ctype(&p)));
    Ok(FullMessage {
        has_attachments: !attachments.is_empty(),
        body: Body {
            html,
            text,
            attachments,
            cc: addrs(msg.cc()),
            reply_to: addrs(msg.reply_to()),
            has_remote,
            invite,
            pgp: pgp.to_string(),
        },
    })
}

fn protocol(p: &mail_parser::MessagePart<'_>) -> String {
    p.content_type()
        .and_then(|c| c.attribute("protocol"))
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// What OpenPGP a letter holds: "encrypted" (PGP/MIME or an armored message
/// in its text), "signed", "key" (a key attached or in the Autocrypt header) or "".
fn pgp_kind(msg: &mail_parser::Message<'_>) -> &'static str {
    let mut signed = false;
    let mut key = msg.headers().get("Autocrypt").is_some();
    for p in msg.parts() {
        match part_ctype(&p).as_str() {
            "multipart/encrypted" if protocol(&p) == "application/pgp-encrypted" => {
                return "encrypted"
            }
            "multipart/signed" if protocol(&p) == "application/pgp-signature" => signed = true,
            "application/pgp-keys" => key = true,
            _ => {}
        }
    }
    for t in msg.text_bodies() {
        if t.contains("-----BEGIN PGP MESSAGE-----") {
            return "encrypted";
        }
        signed |= t.contains("-----BEGIN PGP SIGNED MESSAGE-----");
    }
    if signed {
        "signed"
    } else if key {
        "key"
    } else {
        ""
    }
}

fn is_calendar(ctype: &str) -> bool {
    matches!(
        ctype,
        "text/calendar" | "application/ics" | "text/x-vcalendar"
    )
}

/// The invitation in a message: its first calendar part, as text. An
/// invitation's own part (with METHOD) is preferred over a plain .ics file.
pub fn calendar_part(raw: &[u8]) -> Option<String> {
    let msg = MessageParser::default().parse(raw)?;
    let mut found: Option<String> = None;
    for p in msg.parts() {
        if !is_calendar(&part_ctype(&p)) {
            continue;
        }
        let text = String::from_utf8_lossy(&p.decoded()).into_owned();
        if !text.contains("BEGIN:VCALENDAR") {
            continue;
        }
        if text.contains("METHOD:") {
            return Some(text);
        }
        found.get_or_insert(text);
    }
    found
}

/// (filename, content type, decoded bytes) of the `index`-th attachment.
pub fn attachment(raw: &[u8], index: usize) -> Result<(String, String, Vec<u8>)> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| anyhow!("cannot parse message"))?;
    let part = msg
        .attachments()
        .nth(index)
        .ok_or_else(|| anyhow!("attachment not found"))?;
    let ctype = part_ctype(&part);
    let name = part
        .attachment_name()
        .map(str::to_string)
        .unwrap_or_else(|| format!("attachment-{}{}", index + 1, ext_for(&ctype)));
    Ok((name, ctype, part.decoded().into_owned()))
}

/// Very small HTML → text conversion for the plain-text alternative.
pub fn html_to_text(html: &str) -> String {
    static BR: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static STYLE: OnceLock<Regex> = OnceLock::new();
    static LINES: OnceLock<Regex> = OnceLock::new();
    let s = re(
        &STYLE,
        r"(?is)<(style|head|script)\b.*?</(style|head|script)\s*>",
    )
    .replace_all(html, "");
    let s = re(&BR, r"(?i)<br\s*/?>").replace_all(&s, "\n");
    let s = re(&BLOCK, r"(?i)</(p|div|li|tr|h[1-6]|blockquote)\s*>").replace_all(&s, "\n");
    let s = re(&TAG, r"(?s)<[^>]*>").replace_all(&s, "");
    let s = s
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    re(&LINES, r"\n{3,}")
        .replace_all(s.trim(), "\n\n")
        .into_owned()
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_fetch_parses_preview_and_subject() {
        let h = HeaderFetch {
            uid: 7,
            seen: false,
            flagged: true,
            answered: false,
            deleted: false,
            internal_date: Some(1_700_000_000_000),
            size: 1000,
            header: b"From: =?UTF-8?B?0J7Qu9C10LM=?= <oleg@example.com>\r\nTo: a@b.c\r\nSubject: =?UTF-8?Q?=D0=9F=D1=80=D0=B8=D0=B2=D0=B5=D1=82?=\r\nDate: Tue, 14 Nov 2023 10:00:00 +0000\r\nContent-Type: multipart/alternative; boundary=\"b1\"\r\n\r\n".to_vec(),
            text: b"--b1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n0J/RgNC40LLQtdGCINC80LjRgCEg0JrQsNC6INC00LXQu9CwPw==\r\n--b1\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>ignored".to_vec(),
        };
        let m = parse_header_fetch(&h);
        assert_eq!(m.subject, "Привет");
        assert_eq!(m.from.name, "Олег");
        assert_eq!(m.from.address, "oleg@example.com");
        assert_eq!(m.preview, "Привет мир! Как дела?");
        assert!(m.flagged && !m.seen);
        assert_eq!(m.date, 1_699_956_000_000);
    }

    #[test]
    fn full_message_inlines_cid_and_detects_remote() {
        let raw = b"From: a@b.c\r\nSubject: x\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n--r\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo@x\"><img src=\"https://t.example/p.gif\">\r\n--r\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--r--\r\n";
        let f = parse_full(raw).unwrap();
        let html = f.body.html.unwrap();
        assert!(html.contains("data:image/png;base64,"), "{html}");
        assert!(f.body.has_remote);
        assert!(f.body.attachments.is_empty());
    }

    #[test]
    fn previews_without_openpgp_armour() {
        let signed = "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\nHello there.\n- -- dashes\n-----BEGIN PGP SIGNATURE-----\n\niHUEARYKAB0\n-----END PGP SIGNATURE-----\n";
        assert_eq!(
            clean_preview(&without_armour(signed), 220),
            "Hello there. -- dashes"
        );
        let inline =
            "Before.\n\n-----BEGIN PGP MESSAGE-----\n\nhF4DwaHX\n-----END PGP MESSAGE-----\nAfter.";
        assert_eq!(
            clean_preview(&without_armour(inline), 220),
            "Before. After."
        );
        assert_eq!(without_armour("plain"), "plain");
    }

    #[test]
    fn signature_files_are_no_attachments_in_the_list() {
        let signed = "From: a@b.test\r\nSubject: s\r\nContent-Type: multipart/signed; micalg=pgp-sha256; protocol=\"application/pgp-signature\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\r\n-----BEGIN PGP SIGNATURE-----\r\n\r\nAA==\r\n-----END PGP SIGNATURE-----\r\n--b--\r\n";
        let (header, text) = signed.split_at(signed.find("--b\r\n").unwrap());
        let m = parse_header_fetch(&crate::imap::HeaderFetch {
            uid: 1,
            seen: false,
            flagged: false,
            answered: false,
            deleted: false,
            internal_date: None,
            size: 0,
            header: header.as_bytes().to_vec(),
            text: text.as_bytes().to_vec(),
        });
        assert!(!m.has_attachments);
        assert_eq!(m.preview, "hi");
    }
}
