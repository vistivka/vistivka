//! vCard 3.0 / 4.0: reading cards into `Person` and writing them back.
//!
//! Only the fields Vistivka edits are taken apart; when a card came from a
//! server, the lines Vistivka does not know (IMPP, X-…, extra photos) are kept
//! from the server's copy, so editing a name does not lose them there.

use crate::models::{Labeled, Person};

/// One content line: NAME;PARAM=a,b:value (unfolded, group prefix dropped).
#[derive(Debug, Clone)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, key: &str) -> Vec<String> {
        self.params
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key))
            .flat_map(|(_, v)| v.split(','))
            .map(|v| v.trim_matches('"').to_lowercase())
            .collect()
    }

    /// TYPE=work / TYPE=cell, and vCard 2.1's bare ";WORK".
    fn types(&self) -> Vec<String> {
        let mut t = self.param("type");
        t.extend(
            self.params
                .iter()
                .filter(|(_, v)| v.is_empty())
                .map(|(k, _)| k.to_lowercase()),
        );
        t
    }
}

/// Lines folded onto the next one (starting with a space or tab) joined back.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&line[1..]);
        } else if !line.trim().is_empty() {
            out.push(line.to_string());
        }
    }
    // Quoted-printable soft breaks (vCard 2.1): "=" at the end continues the line.
    let mut joined: Vec<String> = Vec::new();
    for l in out {
        match joined.last_mut() {
            Some(prev)
                if prev.ends_with('=') && prev.to_uppercase().contains("QUOTED-PRINTABLE") =>
            {
                prev.pop();
                prev.push_str(&l);
            }
            _ => joined.push(l),
        }
    }
    joined
}

fn parse_line(l: &str) -> Option<Line> {
    // The value starts at the first ":" outside quotes.
    let mut quoted = false;
    let split = l.char_indices().find(|&(_, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?;
    let (head, value) = (&l[..split.0], &l[split.0 + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?;
    let name = name
        .rsplit('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_uppercase();
    let params = parts
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
            None => (p.trim().to_string(), String::new()),
        })
        .collect::<Vec<_>>();
    let mut line = Line {
        name,
        params,
        value: value.to_string(),
    };
    if line
        .param("encoding")
        .iter()
        .any(|e| e == "quoted-printable")
    {
        line.value = quoted_printable(&line.value);
    }
    Some(line)
}

fn quoted_printable(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The text of a value: \n, \, \; and \\ undone.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A structured value (N, ADR, ORG) cut at unescaped ";".
fn components(s: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(n) = it.next() {
                    parts.last_mut().unwrap().push('\\');
                    parts.last_mut().unwrap().push(n);
                }
            }
            ';' => parts.push(String::new()),
            _ => parts.last_mut().unwrap().push(c),
        }
    }
    parts
        .iter()
        .map(|p| unescape(p).trim().to_string())
        .collect()
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// home / work / mobile / other, as Vistivka shows them.
fn label(types: &[String], phone: bool) -> String {
    if phone
        && types
            .iter()
            .any(|t| t == "cell" || t == "mobile" || t == "iphone")
    {
        return "mobile".into();
    }
    for t in ["work", "home"] {
        if types.iter().any(|x| x == t) {
            return t.into();
        }
    }
    if types.iter().any(|t| t == "other" || t == "x-other") {
        return "other".into();
    }
    String::new()
}

/// Every card in a .vcf text.
pub fn parse_all(text: &str) -> Vec<Person> {
    let lines = unfold(text);
    let mut out = Vec::new();
    let mut card: Option<Vec<String>> = None;
    for l in lines {
        let upper = l.trim().to_uppercase();
        if upper == "BEGIN:VCARD" {
            card = Some(vec![l]);
        } else if upper == "END:VCARD" {
            if let Some(mut c) = card.take() {
                c.push(l);
                if let Some(p) = parse_card(&c) {
                    out.push(p);
                }
            }
        } else if let Some(c) = card.as_mut() {
            c.push(l);
        }
    }
    out
}

/// One card (its unfolded lines, BEGIN and END included).
fn parse_card(raw: &[String]) -> Option<Person> {
    let mut p = Person::default();
    let mut adr_label = String::new();
    for l in raw.iter().filter_map(|l| parse_line(l)) {
        match l.name.as_str() {
            "FN" => p.name = unescape(&l.value).trim().to_string(),
            "N" => {
                let c = components(&l.value);
                p.last = c.first().cloned().unwrap_or_default();
                p.first = c.get(1).cloned().unwrap_or_default();
            }
            "EMAIL" => {
                let v = unescape(&l.value).trim().to_string();
                if !v.is_empty() {
                    let entry = Labeled {
                        value: v,
                        label: label(&l.types(), false),
                    };
                    // PREF first.
                    if l.types().iter().any(|t| t == "pref") || !l.param("pref").is_empty() {
                        p.emails.insert(0, entry);
                    } else {
                        p.emails.push(entry);
                    }
                }
            }
            "TEL" => {
                let v = unescape(l.value.trim_start_matches("tel:"))
                    .trim()
                    .to_string();
                if !v.is_empty() {
                    p.phones.push(Labeled {
                        value: v,
                        label: label(&l.types(), true),
                    });
                }
            }
            "ORG" => {
                p.org = components(&l.value)
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
            "TITLE" => p.title = unescape(&l.value).trim().to_string(),
            "BDAY" => p.birthday = birthday(&l.value),
            "ADR" if p.address.is_empty() => {
                // PO box; extended; street; city; region; code; country.
                let c = components(&l.value);
                let street = [c.get(2), c.get(1), c.first()]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                let city = [c.get(5), c.get(3)]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                p.address = [
                    street,
                    city,
                    c.get(4).cloned().unwrap_or_default(),
                    c.get(6).cloned().unwrap_or_default(),
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
                let lab = l.param("label");
                if let Some(x) = lab.first() {
                    adr_label = unescape(x);
                }
            }
            "URL" if p.url.is_empty() => p.url = unescape(&l.value).trim().to_string(),
            "NOTE" => p.note = unescape(&l.value).trim().to_string(),
            "UID" => p.uid = l.value.trim().to_string(),
            "PHOTO" if p.photo.is_empty() => p.photo = photo(&l),
            _ => {}
        }
    }
    if p.address.is_empty() && !adr_label.is_empty() {
        p.address = adr_label;
    }
    if p.name.is_empty() {
        p.name = [p.first.as_str(), p.last.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    if p.name.is_empty() {
        p.name = p.org.clone();
    }
    if p.name.is_empty() {
        p.name = p
            .emails
            .first()
            .map(|e| e.value.clone())
            .unwrap_or_default();
    }
    if p.name.is_empty() && p.phones.is_empty() {
        return None;
    }
    p.vcard = raw.join("\r\n") + "\r\n";
    Some(p)
}

/// 19850412, 1985-04-12, --0412 (no year) → 1985-04-12 / --04-12.
fn birthday(v: &str) -> String {
    let d: String = v.trim().chars().take_while(|c| *c != 'T').collect();
    let digits: String = d.chars().filter(char::is_ascii_digit).collect();
    if d.starts_with("--") && digits.len() == 4 {
        return format!("--{}-{}", &digits[..2], &digits[2..]);
    }
    if digits.len() == 8 {
        return format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..]);
    }
    d
}

/// A small picture as a data: URL (large ones are left on the server).
fn photo(l: &Line) -> String {
    let v = l.value.trim();
    if v.starts_with("data:") {
        return if v.len() < 200_000 {
            v.to_string()
        } else {
            String::new()
        };
    }
    let b64 = l
        .param("encoding")
        .iter()
        .any(|e| e == "b" || e == "base64");
    if !b64 || v.len() > 200_000 {
        return String::new();
    }
    let kind = l
        .param("type")
        .into_iter()
        .find(|t| ["jpeg", "jpg", "png", "gif", "webp"].contains(&t.as_str()))
        .unwrap_or_else(|| "jpeg".into());
    let kind = if kind == "jpg" {
        "jpeg".to_string()
    } else {
        kind
    };
    format!("data:image/{kind};base64,{}", v.replace(' ', ""))
}

/// Lines longer than 75 bytes folded, as RFC 6350 asks.
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0;
    for c in line.chars() {
        if len + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

/// The fields Vistivka writes itself; other lines of the server's copy are kept.
const OWN: [&str; 15] = [
    "BEGIN", "END", "VERSION", "PRODID", "REV", "FN", "N", "EMAIL", "TEL", "ORG", "TITLE", "BDAY",
    "ADR", "URL", "NOTE",
];

/// The card for `p` (vCard 3.0, which every server takes).
pub fn write(p: &Person) -> String {
    let mut out = String::new();
    let mut put = |l: String| out.push_str(&fold(&l));
    put("BEGIN:VCARD".into());
    put("VERSION:3.0".into());
    put("PRODID:-//Vistivka//Contacts//EN".into());
    put(format!(
        "UID:{}",
        if p.uid.is_empty() { &p.id } else { &p.uid }
    ));
    put(format!("FN:{}", escape(&p.name)));
    put(format!("N:{};{};;;", escape(&p.last), escape(&p.first)));
    let ty = |label: &str, phone: bool| match label {
        "mobile" if phone => ";TYPE=CELL".to_string(),
        "work" => ";TYPE=WORK".into(),
        "home" => ";TYPE=HOME".into(),
        "other" => ";TYPE=OTHER".into(),
        _ => String::new(),
    };
    for (i, e) in p.emails.iter().enumerate() {
        let pref = if i == 0 && p.emails.len() > 1 {
            ";TYPE=PREF"
        } else {
            ""
        };
        put(format!(
            "EMAIL;TYPE=INTERNET{}{pref}:{}",
            ty(&e.label, false),
            escape(&e.value)
        ));
    }
    for t in &p.phones {
        put(format!("TEL{}:{}", ty(&t.label, true), escape(&t.value)));
    }
    if !p.org.is_empty() {
        put(format!("ORG:{}", escape(&p.org)));
    }
    if !p.title.is_empty() {
        put(format!("TITLE:{}", escape(&p.title)));
    }
    if !p.birthday.is_empty() {
        put(format!("BDAY:{}", p.birthday));
    }
    if !p.address.is_empty() {
        // Free text: the whole address as the street, plus a label.
        put(format!(
            "ADR;LABEL=\"{}\":;;{};;;;",
            escape(&p.address).replace('"', "'"),
            escape(&p.address)
        ));
    }
    if !p.url.is_empty() {
        put(format!("URL:{}", escape(&p.url)));
    }
    if !p.note.is_empty() {
        put(format!("NOTE:{}", escape(&p.note)));
    }
    if let Some(rest) = p.photo.strip_prefix("data:image/") {
        if let Some((kind, data)) = rest.split_once(";base64,") {
            put(format!(
                "PHOTO;ENCODING=b;TYPE={}:{data}",
                kind.to_uppercase()
            ));
        }
    }
    // What the server's copy had besides.
    let photo_written = p.photo.starts_with("data:");
    for l in unfold(&p.vcard) {
        let Some(line) = parse_line(&l) else { continue };
        if OWN.contains(&line.name.as_str())
            || line.name == "UID"
            || (line.name == "PHOTO" && photo_written)
        {
            continue;
        }
        if line.name == "PHOTO" && p.photo.is_empty() {
            // Taken off here: not carried over.
            continue;
        }
        put(l);
    }
    put(format!(
        "REV:{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    ));
    put("END:VCARD".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Olena Koval\r\nN:Koval;Olena;;;\r\nEMAIL;TYPE=INTERNET;TYPE=WORK:olena@work.example\r\nEMAIL;TYPE=INTERNET;TYPE=HOME;TYPE=PREF:olena@home.example\r\nTEL;TYPE=CELL:+380 67 123 45 67\r\nitem1.ADR;TYPE=HOME:;;вул. Сагайдачного\\, 5;Київ;;04070;Україна\r\nORG:Sun LLC;Sales\r\nTITLE:Manager\r\nBDAY:1990-04-12\r\nNOTE:Line one\\nline two\\; with semicolon\r\nIMPP:xmpp:olena@example\r\nX-CUSTOM;foo=bar:kept\r\nUID:abc-123\r\nEND:VCARD\r\n";

    #[test]
    fn reads_a_card() {
        let p = &parse_all(GOOGLE)[0];
        assert_eq!(p.name, "Olena Koval");
        assert_eq!((p.first.as_str(), p.last.as_str()), ("Olena", "Koval"));
        assert_eq!(p.emails[0].value, "olena@home.example");
        assert_eq!(p.emails[0].label, "home");
        assert_eq!(p.emails[1].label, "work");
        assert_eq!(
            (p.phones[0].value.as_str(), p.phones[0].label.as_str()),
            ("+380 67 123 45 67", "mobile")
        );
        assert_eq!(p.org, "Sun LLC, Sales");
        assert_eq!(p.birthday, "1990-04-12");
        assert_eq!(p.address, "вул. Сагайдачного, 5\n04070 Київ\nУкраїна");
        assert_eq!(p.note, "Line one\nline two; with semicolon");
        assert_eq!(p.uid, "abc-123");
    }

    #[test]
    fn writes_back_keeping_the_rest() {
        let mut p = parse_all(GOOGLE).remove(0);
        p.name = "Olena K.".into();
        p.note = "new; note".into();
        let out = write(&p);
        assert!(out.contains("FN:Olena K.\r\n"));
        assert!(out.contains("NOTE:new\\; note\r\n"));
        assert!(out.contains("IMPP:xmpp:olena@example\r\n"));
        assert!(out.contains("X-CUSTOM;foo=bar:kept\r\n"));
        assert!(out.contains("UID:abc-123\r\n"));
        assert_eq!(out.matches("FN:").count(), 1);
        // And reads the same again.
        let again = &parse_all(&out)[0];
        assert_eq!(again.emails, p.emails);
        assert_eq!(again.phones, p.phones);
        assert_eq!(again.note, "new; note");
        assert_eq!(again.birthday, p.birthday);
    }

    #[test]
    fn several_kinds_of_cards() {
        let text = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=D0=9F=D0=B5=D1=82=D1=80=D0=BE=D0=B2;=D0=9F=D0=B5=D1=82=D1=80=D0=BE\nTEL;CELL;PREF:+380501112233\nEND:VCARD\nBEGIN:VCARD\nVERSION:4.0\nFN:Long\n  Name\nEMAIL;TYPE=work:a@b.c\nBDAY:--0412\nPHOTO:data:image/png;base64,iVBORw0KGgo=\nEND:VCARD\nBEGIN:VCARD\nVERSION:3.0\nEND:VCARD\n";
        let all = parse_all(text);
        assert_eq!(all.len(), 2, "an empty card is skipped");
        assert_eq!(all[0].name, "Петро Петров");
        assert_eq!(all[0].phones[0].label, "mobile");
        assert_eq!(all[1].name, "Long Name");
        assert_eq!(all[1].birthday, "--04-12");
        assert_eq!(all[1].photo, "data:image/png;base64,iVBORw0KGgo=");
    }

    #[test]
    fn long_lines_are_folded() {
        let p = Person {
            id: "x".into(),
            name: "Name".into(),
            note: "слово ".repeat(40),
            ..Default::default()
        };
        let out = write(&p);
        assert!(out.split("\r\n").all(|l| l.len() <= 76));
        assert_eq!(parse_all(&out)[0].note, "слово ".repeat(40).trim());
    }
}
