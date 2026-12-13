//! The .mbox format (many messages in one file, as Thunderbird, Apple Mail and
//! Google Takeout keep them) and the bits of a message header an import needs.
//!
//! Written as mboxrd: a "From " line before each message, body lines that
//! start with ">*From " get one more ">", LF line ends. Read leniently: a
//! "From " line counts as a separator at the start of the file or after an
//! empty line, and one ">" is taken off quoted "From " lines.

use std::io::{self, BufRead};

use chrono::{DateTime, FixedOffset};

/// Message state kept in mbox headers by Thunderbird (X-Mozilla-Status) and by
/// mutt and other Unix mail programs (Status, X-Status).
const STATE_HEADERS: [&str; 5] = [
    "x-mozilla-status",
    "x-mozilla-status2",
    "x-mozilla-keys",
    "status",
    "x-status",
];

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct State {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    /// Thunderbird leaves deleted messages in the file until it compacts it.
    pub deleted: bool,
}

// ---- writing ------------------------------------------------------------------

/// "From - Thu Dec 10 14:00:00 2026" (the separator line, without the line end).
pub fn from_line(date: Option<DateTime<FixedOffset>>) -> String {
    let d = date
        .map(|d| d.naive_utc())
        .unwrap_or_else(|| chrono::Utc::now().naive_utc());
    format!("From - {}", d.format("%a %b %e %H:%M:%S %Y"))
}

fn is_from(line: &[u8]) -> bool {
    let rest = &line[line.iter().take_while(|&&b| b == b'>').count()..];
    rest.starts_with(b"From ")
}

/// One message in mbox form: separator, state headers, the message with LF
/// line ends and quoted "From " lines, an empty line.
pub fn write_message(
    out: &mut Vec<u8>,
    raw: &[u8],
    state: State,
    date: Option<DateTime<FixedOffset>>,
) {
    out.extend_from_slice(from_line(date).as_bytes());
    out.push(b'\n');
    let mut moz = 0u16;
    if state.seen {
        moz |= 0x0001;
    }
    if state.answered {
        moz |= 0x0002;
    }
    if state.flagged {
        moz |= 0x0004;
    }
    out.extend_from_slice(format!("X-Mozilla-Status: {moz:04x}\n").as_bytes());
    out.extend_from_slice(if state.seen {
        b"Status: RO\n"
    } else {
        b"Status: O\n"
    });
    let mut xs = String::new();
    if state.answered {
        xs.push('A');
    }
    if state.flagged {
        xs.push('F');
    }
    if !xs.is_empty() {
        out.extend_from_slice(format!("X-Status: {xs}\n").as_bytes());
    }
    let raw = strip_state_headers(raw);
    let mut ended = true;
    for line in raw.split_inclusive(|&b| b == b'\n') {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        let body = body.strip_suffix(b"\r").unwrap_or(body);
        if is_from(body) {
            out.push(b'>');
        }
        out.extend_from_slice(body);
        out.push(b'\n');
        ended = true;
    }
    if !ended {
        out.push(b'\n');
    }
    out.push(b'\n');
}

// ---- reading ------------------------------------------------------------------

/// Messages of an mbox file, one at a time (files can be gigabytes).
pub struct Reader<R> {
    r: R,
    /// Bytes read so far, for progress.
    pub read: u64,
    started: bool,
    done: bool,
}

impl<R: BufRead> Reader<R> {
    pub fn new(r: R) -> Self {
        Self {
            r,
            read: 0,
            started: false,
            done: false,
        }
    }

    /// The next message (LF or CRLF as in the file, quoting undone), or None at the end.
    pub fn next_message(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.done {
            return Ok(None);
        }
        let mut msg = Vec::new();
        let mut line = Vec::new();
        let mut prev_blank = true;
        loop {
            line.clear();
            let n = self.r.read_until(b'\n', &mut line)?;
            if n == 0 {
                self.done = true;
                break;
            }
            self.read += n as u64;
            let text = trim_eol(&line);
            let first = !self.started && text.starts_with(b"From ");
            if first || (prev_blank && is_separator(text)) {
                if !self.started {
                    // The file's first separator.
                    self.started = true;
                    prev_blank = false;
                    continue;
                }
                if !msg.is_empty() {
                    break;
                }
                continue;
            }
            self.started = true;
            prev_blank = text.is_empty();
            if text.first() == Some(&b'>') && is_from(text) {
                msg.extend_from_slice(&line[1..]);
            } else {
                msg.extend_from_slice(&line);
            }
        }
        // The empty line before the next separator belongs to the format.
        if msg.ends_with(b"\r\n\r\n") {
            msg.truncate(msg.len() - 2);
        } else if msg.ends_with(b"\n\n") {
            msg.truncate(msg.len() - 1);
        }
        if msg.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(None);
        }
        Ok(Some(msg))
    }
}

/// A real separator: "From <sender> <date>", the date with a time and a year
/// ("From - Mon Dec  7 10:00:00 2026"), so a body line "From the team" after
/// an empty line in an unquoted file is not one.
fn is_separator(text: &[u8]) -> bool {
    let Some(rest) = text.strip_prefix(b"From ") else {
        return false;
    };
    let rest = rest.splitn(2, |&b| b == b' ').nth(1).unwrap_or(&[]);
    let time = rest.windows(5).any(|w| {
        w[0].is_ascii_digit()
            && w[1].is_ascii_digit()
            && w[2] == b':'
            && w[3].is_ascii_digit()
            && w[4].is_ascii_digit()
    });
    let year = rest.windows(4).enumerate().any(|(i, w)| {
        w.iter().all(u8::is_ascii_digit)
            && (i == 0 || !rest[i - 1].is_ascii_digit())
            && rest.get(i + 4).is_none_or(|b| !b.is_ascii_digit())
            && matches!(w[0], b'1' | b'2')
    });
    time && year
}

fn trim_eol(line: &[u8]) -> &[u8] {
    let l = line.strip_suffix(b"\n").unwrap_or(line);
    l.strip_suffix(b"\r").unwrap_or(l)
}

/// Whether a file starts like an mbox ("From " line) rather than one message.
pub fn looks_like_mbox(start: &[u8]) -> bool {
    let start = start.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(start);
    start.starts_with(b"From ")
}

// ---- headers ------------------------------------------------------------------

/// Where the header block ends (the offset of the body), or the whole length.
fn header_end(raw: &[u8]) -> usize {
    let mut i = 0;
    while i < raw.len() {
        let end = raw[i..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(raw.len(), |p| i + p + 1);
        if trim_eol(&raw[i..end]).is_empty() {
            return i;
        }
        i = end;
    }
    raw.len()
}

/// Header fields as (lowercase name, unfolded value).
fn header_fields(raw: &[u8]) -> Vec<(String, String)> {
    let head = String::from_utf8_lossy(&raw[..header_end(raw)]);
    let mut out: Vec<(String, String)> = Vec::new();
    for line in head.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            out.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    out
}

/// The message's state from the headers mail programs leave in mbox files;
/// a message that says nothing counts as read.
pub fn state_of(raw: &[u8]) -> State {
    let fields = header_fields(raw);
    let get = |n: &str| fields.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    if let Some(v) = get("x-mozilla-status").and_then(|v| u16::from_str_radix(v.trim(), 16).ok()) {
        return State {
            seen: v & 0x1 != 0,
            answered: v & 0x2 != 0,
            flagged: v & 0x4 != 0,
            deleted: v & 0x8 != 0,
        };
    }
    let x = get("x-status").unwrap_or("");
    let mut s = State {
        seen: true,
        flagged: x.contains('F'),
        answered: x.contains('A'),
        deleted: x.contains('D'),
    };
    if let Some(st) = get("status") {
        s.seen = st.contains('R');
    } else if let Some(labels) = get("x-gmail-labels") {
        let labels: Vec<&str> = labels.split(',').map(str::trim).collect();
        s.seen = !labels.iter().any(|l| l.eq_ignore_ascii_case("unread"));
        s.flagged |= labels.iter().any(|l| l.eq_ignore_ascii_case("starred"));
    }
    s
}

/// The Message-ID without angle brackets, lowercase, if there is one.
pub fn message_id(raw: &[u8]) -> Option<String> {
    header_fields(raw)
        .into_iter()
        .find(|(k, _)| k == "message-id")
        .map(|(_, v)| {
            v.trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|v| !v.is_empty())
}

/// The Date header, if it can be read.
pub fn date(raw: &[u8]) -> Option<DateTime<FixedOffset>> {
    let v = header_fields(raw).into_iter().find(|(k, _)| k == "date")?.1;
    // "Thu, 10 Dec 2026 14:00:00 +0200 (EET)": the comment is not RFC 2822.
    let v = v.split(" (").next().unwrap_or(&v).trim();
    DateTime::parse_from_rfc2822(v).ok()
}

/// IMAP INTERNALDATE for APPEND, quoted: "10-Dec-2026 14:00:00 +0200".
pub fn imap_date(d: DateTime<FixedOffset>) -> String {
    format!("\"{}\"", d.format("%d-%b-%Y %H:%M:%S %z"))
}

/// The message without the mbox state headers (they belong to the file, not
/// to the message), with CRLF line ends as IMAP wants.
pub fn for_upload(raw: &[u8]) -> Vec<u8> {
    let raw = strip_state_headers(raw);
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 40);
    let mut prev = 0u8;
    for &b in &raw {
        if b == b'\n' && prev != b'\r' {
            out.push(b'\r');
        }
        out.push(b);
        prev = b;
    }
    out
}

fn strip_state_headers(raw: &[u8]) -> Vec<u8> {
    let end = header_end(raw);
    let mut out = Vec::with_capacity(raw.len());
    let mut skipping = false;
    let mut i = 0;
    while i < end {
        let stop = raw[i..end]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(end, |p| i + p + 1);
        let line = &raw[i..stop];
        let folded = line.first().is_some_and(|b| *b == b' ' || *b == b'\t');
        if !folded {
            let name = line.split(|&b| b == b':').next().unwrap_or(&[]);
            let name = String::from_utf8_lossy(name).trim().to_ascii_lowercase();
            skipping = line.contains(&b':') && STATE_HEADERS.contains(&name.as_str());
        }
        if !skipping {
            out.extend_from_slice(line);
        }
        i = stop;
    }
    out.extend_from_slice(&raw[end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &[u8] = b"Message-ID: <A1@x>\r\nDate: Thu, 10 Dec 2026 14:00:00 +0200 (EET)\r\nSubject: one\r\n\r\nFrom here on\r\n>From quoted\r\nend\r\n";
    const B: &[u8] = b"Message-ID: <b2@x>\r\nSubject: two\r\n\r\nbody\r\n";

    fn all(data: &[u8]) -> Vec<Vec<u8>> {
        let mut r = Reader::new(data);
        let mut out = Vec::new();
        while let Some(m) = r.next_message().unwrap() {
            out.push(m);
        }
        assert_eq!(r.read, data.len() as u64);
        out
    }

    #[test]
    fn round_trip() {
        let mut file = Vec::new();
        let seen = State {
            seen: true,
            flagged: true,
            ..Default::default()
        };
        write_message(&mut file, A, seen, date(A));
        write_message(&mut file, B, State::default(), None);
        let text = String::from_utf8_lossy(&file);
        assert!(text.starts_with("From - Thu Dec 10 12:00:00 2026\n"));
        assert!(text.contains("\n>From here on\n>>From quoted\n"));
        let msgs = all(&file);
        assert_eq!(msgs.len(), 2);
        assert_eq!(state_of(&msgs[0]), seen);
        assert_eq!(state_of(&msgs[1]), State::default());
        // Back on the server: the message as it was, CRLF, no mbox headers.
        assert_eq!(for_upload(&msgs[0]), A);
        assert_eq!(for_upload(&msgs[1]), B);
        assert_eq!(message_id(&msgs[0]).as_deref(), Some("a1@x"));
        assert_eq!(
            imap_date(date(A).unwrap()),
            "\"10-Dec-2026 14:00:00 +0200\""
        );
    }

    #[test]
    fn thunderbird_and_takeout_files() {
        let tb = b"From - Mon Dec  7 10:00:00 2026\r\nX-Mozilla-Status: 0009\r\nX-Mozilla-Status2: 00000000\r\nSubject: gone\r\n\r\nx\r\n\r\nFrom - Mon Dec  7 11:00:00 2026\r\nX-Mozilla-Status: 0000\r\nSubject: new\r\n\r\ny\r\n";
        let msgs = all(tb);
        assert_eq!(msgs.len(), 2);
        assert!(state_of(&msgs[0]).deleted);
        assert!(!state_of(&msgs[1]).seen);
        assert_eq!(for_upload(&msgs[1]), b"Subject: new\r\n\r\ny\r\n");

        let takeout = b"From 1790000000000000000@xxx Mon Dec 07 10:00:00 +0000 2026\nX-GM-THRID: 1\nX-Gmail-Labels: Inbox,Unread,Starred\nSubject: s\n\nFrom the team\n";
        let msgs = all(takeout);
        // "From the team" after an empty line is body text, not a separator.
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].ends_with(b"\n\nFrom the team\n"));
        let s = state_of(&msgs[0]);
        assert!(!s.seen && s.flagged);
        assert!(looks_like_mbox(takeout));
        assert!(!looks_like_mbox(A));
    }

    #[test]
    fn folded_state_header_is_dropped_whole() {
        let raw = b"X-Mozilla-Keys: one\r\n two\r\nSubject: s\r\n\r\nb\r\n";
        assert_eq!(for_upload(raw), b"Subject: s\r\n\r\nb\r\n");
    }
}
