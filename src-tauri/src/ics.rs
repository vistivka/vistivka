//! iCalendar (RFC 5545): events read from .ics text and written back, and
//! their occurrences in a window (repeats, exceptions, changed occurrences).
//!
//! Times are kept as the calendar wrote them: "2026-12-11" (a whole day),
//! "2026-12-11T10:00:00" with a time zone (`tz`, IANA name; "" is the
//! computer's own), or "2026-12-11T08:00:00Z" (UTC). As with vCard, the lines
//! of a server's copy that Vistivka does not edit are carried over.

use std::str::FromStr;

use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone,
    Utc, Weekday,
};
use serde::{Deserialize, Serialize};

// ---- the model -------------------------------------------------------------------

/// Someone invited, or the organizer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Attendee {
    pub email: String,
    pub name: String,
    /// NEEDS-ACTION, ACCEPTED, DECLINED, TENTATIVE (lower case).
    pub status: String,
}

/// One occurrence of a repeating event changed (or cancelled) on its own.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Moved {
    /// Which occurrence: its original start.
    pub of: String,
    pub start: String,
    pub end: String,
    pub summary: String,
    pub location: String,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalEvent {
    pub id: String,
    /// The calendar: "local" or a CalDAV one's id.
    pub cal: String,
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub description: String,
    pub url: String,
    pub all_day: bool,
    pub start: String,
    /// Exclusive (a one-day event ends the next day).
    pub end: String,
    pub tz: String,
    /// The repeat rule as written (FREQ=WEEKLY;BYDAY=MO…), "" for none.
    pub rrule: String,
    /// Occurrences taken out (same form as `start`).
    pub exdates: Vec<String>,
    pub moved: Vec<Moved>,
    /// Reminders: minutes before the start.
    pub alarms: Vec<i64>,
    /// confirmed, tentative, cancelled
    pub status: String,
    pub organizer: Option<Attendee>,
    pub attendees: Vec<Attendee>,
    pub sequence: i64,
    /// Unix ms of the last change here.
    pub updated: i64,
    /// CalDAV: where it is, its version, the server's copy.
    pub href: String,
    pub etag: String,
    pub ics: String,
    pub dirty: bool,
}

/// One occurrence in a window, for the calendar views.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub id: String,
    /// Which occurrence of a repeating event (its original start), "" if not repeating.
    pub of: String,
    pub cal: String,
    pub summary: String,
    pub location: String,
    pub all_day: bool,
    /// Unix ms (a whole day: from this computer's midnight).
    pub start: i64,
    pub end: i64,
    pub repeats: bool,
    pub alarms: Vec<i64>,
}

// ---- reading -------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Prop {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
    /// The line as it came (unfolded).
    pub raw: String,
}

impl Prop {
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim_matches('"'))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Comp {
    pub name: String,
    pub props: Vec<Prop>,
    pub subs: Vec<Comp>,
}

impl Comp {
    pub fn get(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Prop> + 'a {
        self.props.iter().filter(move |p| p.name == name)
    }
    fn text(&self, name: &str) -> String {
        self.get(name)
            .map(|p| unescape(&p.value))
            .unwrap_or_default()
    }
}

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
    out
}

fn parse_line(l: &str) -> Option<Prop> {
    let mut quoted = false;
    let at = l.char_indices().find(|&(_, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?;
    let (head, value) = (&l[..at.0], &l[at.0 + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_uppercase();
    let params = parts
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
            None => (p.trim().to_string(), String::new()),
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: value.to_string(),
        raw: l.to_string(),
    })
}

/// The components of an .ics text (usually one VCALENDAR).
pub fn parse(text: &str) -> Vec<Comp> {
    let mut stack: Vec<Comp> = Vec::new();
    let mut top = Vec::new();
    for l in unfold(text) {
        let Some(p) = parse_line(&l) else { continue };
        match p.name.as_str() {
            "BEGIN" => stack.push(Comp {
                name: p.value.trim().to_uppercase(),
                ..Default::default()
            }),
            "END" => {
                if let Some(c) = stack.pop() {
                    match stack.last_mut() {
                        Some(parent) => parent.subs.push(c),
                        None => top.push(c),
                    }
                }
            }
            _ => {
                if let Some(c) = stack.last_mut() {
                    c.props.push(p);
                }
            }
        }
    }
    top
}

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

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// A time zone name as calendars write it: IANA, a Windows name, or a path
/// ending in an IANA name. None: unknown (then the computer's own is used).
pub fn zone(tzid: &str) -> Option<chrono_tz::Tz> {
    let t = tzid.trim().trim_matches('"');
    if let Ok(z) = chrono_tz::Tz::from_str(t) {
        return Some(z);
    }
    if let Some(iana) = WINDOWS_ZONES
        .iter()
        .find(|(w, _)| w.eq_ignore_ascii_case(t))
        .map(|(_, i)| *i)
    {
        return chrono_tz::Tz::from_str(iana).ok();
    }
    // "/freeassociation.sourceforge.net/Tzfile/Europe/Kiev" and the like.
    let parts: Vec<&str> = t.split('/').filter(|s| !s.is_empty()).collect();
    for n in (1..=parts.len().min(3)).rev() {
        if let Ok(z) = chrono_tz::Tz::from_str(&parts[parts.len() - n..].join("/")) {
            return Some(z);
        }
    }
    None
}

/// Windows time zone names Outlook writes, for the common zones.
const WINDOWS_ZONES: [(&str, &str); 34] = [
    ("FLE Standard Time", "Europe/Kyiv"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Romance Standard Time", "Europe/Paris"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("UTC", "UTC"),
    ("Coordinated Universal Time", "UTC"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("Central Asia Standard Time", "Asia/Almaty"),
    ("India Standard Time", "Asia/Kolkata"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Eastern Standard Time", "America/New_York"),
    ("Central Standard Time", "America/Chicago"),
    ("Mountain Standard Time", "America/Denver"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
];

/// A DTSTART-like value in Vistivka's form, and its time zone.
fn when(p: &Prop) -> (String, String, bool) {
    let v = p.value.trim();
    let is_date = p
        .param("VALUE")
        .is_some_and(|x| x.eq_ignore_ascii_case("DATE"))
        || (v.len() == 8 && !v.contains('T'));
    if is_date {
        return (format_date(v), String::new(), true);
    }
    let utc = v.ends_with('Z');
    let digits = v.trim_end_matches('Z');
    let Ok(n) = NaiveDateTime::parse_from_str(digits, "%Y%m%dT%H%M%S") else {
        return (String::new(), String::new(), false);
    };
    if utc {
        return (
            format!("{}Z", n.format("%Y-%m-%dT%H:%M:%S")),
            String::new(),
            false,
        );
    }
    let tz = p
        .param("TZID")
        .map(|t| zone(t).map(|z| z.name().to_string()).unwrap_or_default())
        .unwrap_or_default();
    (n.format("%Y-%m-%dT%H:%M:%S").to_string(), tz, false)
}

fn format_date(v: &str) -> String {
    let d: String = v.chars().filter(char::is_ascii_digit).take(8).collect();
    if d.len() == 8 {
        format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])
    } else {
        v.to_string()
    }
}

/// "P1D", "PT1H30M", "-PT15M" → seconds.
fn duration(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let s = s.strip_prefix('P')?;
    let (mut total, mut num, mut time) = (0i64, String::new(), false);
    for c in s.chars() {
        match c {
            'T' => time = true,
            '0'..='9' => num.push(c),
            _ => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match (c, time) {
                    ('W', _) => 7 * 86400,
                    ('D', _) => 86400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    Some(if neg { -total } else { total })
}

fn person(p: &Prop) -> Attendee {
    Attendee {
        email: p
            .value
            .trim()
            .trim_start_matches("mailto:")
            .trim_start_matches("MAILTO:")
            .to_string(),
        name: p.param("CN").map(unescape).unwrap_or_default(),
        status: p.param("PARTSTAT").unwrap_or("").to_lowercase(),
    }
}

/// The events of an .ics text: a repeating one with its changed occurrences
/// folded in. Each keeps the whole text it came from in `ics`.
pub fn events(text: &str) -> Vec<CalEvent> {
    let mut out: Vec<CalEvent> = Vec::new();
    let mut moved: Vec<(String, Moved)> = Vec::new();
    for cal in parse(text) {
        for v in cal.subs.iter().filter(|c| c.name == "VEVENT") {
            if let Some(rid) = v.get("RECURRENCE-ID") {
                let (of, _, _) = when(rid);
                let (start, _, _) = v.get("DTSTART").map(when).unwrap_or_default();
                let end = end_of(v, &start);
                moved.push((
                    v.text("UID"),
                    Moved {
                        of,
                        start,
                        end,
                        summary: v.text("SUMMARY"),
                        location: v.text("LOCATION"),
                        cancelled: v.text("STATUS").eq_ignore_ascii_case("CANCELLED"),
                    },
                ));
                continue;
            }
            let Some(ds) = v.get("DTSTART") else { continue };
            let (start, tz, all_day) = when(ds);
            if start.is_empty() {
                continue;
            }
            let end = end_of(v, &start);
            let exdates = v
                .all("EXDATE")
                .flat_map(|p| {
                    p.value.split(',').map(move |x| {
                        let q = Prop {
                            value: x.to_string(),
                            ..p.clone()
                        };
                        when(&q).0
                    })
                })
                .filter(|x| !x.is_empty())
                .collect();
            let alarms = v
                .subs
                .iter()
                .filter(|a| a.name == "VALARM")
                .filter_map(|a| a.get("TRIGGER"))
                .filter(|t| {
                    t.param("RELATED")
                        .is_none_or(|r| r.eq_ignore_ascii_case("START"))
                })
                .filter_map(|t| duration(&t.value))
                .map(|s| (-s / 60).max(0))
                .collect();
            out.push(CalEvent {
                uid: v.text("UID"),
                summary: v.text("SUMMARY"),
                location: v.text("LOCATION"),
                description: v.text("DESCRIPTION"),
                url: v.text("URL"),
                all_day,
                start,
                end,
                tz,
                rrule: v
                    .get("RRULE")
                    .map(|p| p.value.trim().to_string())
                    .unwrap_or_default(),
                exdates,
                alarms,
                status: v.text("STATUS").to_lowercase(),
                organizer: v.get("ORGANIZER").map(person),
                attendees: v.all("ATTENDEE").map(person).collect(),
                sequence: v.text("SEQUENCE").trim().parse().unwrap_or(0),
                ics: text.to_string(),
                ..Default::default()
            });
        }
    }
    for (uid, m) in moved {
        if let Some(e) = out.iter_mut().find(|e| e.uid == uid) {
            e.moved.push(m);
        }
    }
    out
}

/// DTEND, or DTSTART + DURATION, or the default length (a day / no time).
fn end_of(v: &Comp, start: &str) -> String {
    if let Some(e) = v.get("DTEND") {
        let (end, _, _) = when(e);
        if !end.is_empty() {
            return end;
        }
    }
    let secs = v.get("DURATION").and_then(|d| duration(&d.value));
    shift(
        start,
        secs.unwrap_or(if start.len() == 10 { 86400 } else { 0 }),
    )
}

/// A time in Vistivka's form moved by some seconds (whole days for dates).
pub fn shift(t: &str, secs: i64) -> String {
    if t.len() == 10 {
        return NaiveDate::parse_from_str(t, "%Y-%m-%d")
            .map(|d| {
                (d + Duration::days(secs / 86400))
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .unwrap_or_else(|_| t.to_string());
    }
    let z = t.ends_with('Z');
    NaiveDateTime::parse_from_str(t.trim_end_matches('Z'), "%Y-%m-%dT%H:%M:%S")
        .map(|n| {
            format!(
                "{}{}",
                (n + Duration::seconds(secs)).format("%Y-%m-%dT%H:%M:%S"),
                if z { "Z" } else { "" }
            )
        })
        .unwrap_or_else(|_| t.to_string())
}

// ---- times -----------------------------------------------------------------------------

/// The moment a time in Vistivka's form stands for (a date: local midnight).
pub fn instant(t: &str, tz: &str) -> Option<DateTime<Utc>> {
    if t.len() == 10 {
        let d = NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?;
        return Local
            .from_local_datetime(&d.and_time(NaiveTime::MIN))
            .earliest()
            .map(|x| x.with_timezone(&Utc));
    }
    if let Some(u) = t.strip_suffix('Z') {
        let n = NaiveDateTime::parse_from_str(u, "%Y-%m-%dT%H:%M:%S").ok()?;
        return Some(Utc.from_utc_datetime(&n));
    }
    let n = NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S").ok()?;
    match zone(tz).filter(|_| !tz.is_empty()) {
        Some(z) => z
            .from_local_datetime(&n)
            .earliest()
            .map(|x| x.with_timezone(&Utc)),
        None => Local
            .from_local_datetime(&n)
            .earliest()
            .map(|x| x.with_timezone(&Utc)),
    }
}

fn rtz(tz: &str, start: &str) -> rrule::Tz {
    if start.ends_with('Z') {
        return rrule::Tz::UTC;
    }
    match zone(tz).filter(|_| !tz.is_empty()) {
        Some(z) => rrule::Tz::Tz(z),
        None => rrule::Tz::LOCAL,
    }
}

/// A start in the rule's own time zone (dates: midnight there).
fn rdt(t: &str, tz: &rrule::Tz) -> Option<DateTime<rrule::Tz>> {
    let n = if t.len() == 10 {
        NaiveDate::parse_from_str(t, "%Y-%m-%d")
            .ok()?
            .and_time(NaiveTime::MIN)
    } else {
        NaiveDateTime::parse_from_str(t.trim_end_matches('Z'), "%Y-%m-%dT%H:%M:%S").ok()?
    };
    tz.from_local_datetime(&n).earliest()
}

/// The same moment written in the rule's form, to compare with EXDATE and RECURRENCE-ID.
fn key_of(d: &DateTime<rrule::Tz>, like: &str) -> String {
    if like.len() == 10 {
        d.format("%Y-%m-%d").to_string()
    } else if like.ends_with('Z') {
        format!("{}Z", d.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%S"))
    } else {
        d.format("%Y-%m-%dT%H:%M:%S").to_string()
    }
}

/// The rule with its UNTIL as a UTC moment, as the rule library wants it
/// (calendars also write a date, or a local time, there).
fn until_utc(rule: &str, tz: &str) -> String {
    rule.split(';')
        .map(|part| {
            let Some((k, v)) = part.split_once('=') else {
                return part.to_string();
            };
            if !k.trim().eq_ignore_ascii_case("UNTIL") || v.trim().ends_with('Z') {
                return part.to_string();
            }
            let v = v.trim();
            // A date: until the end of that day.
            let local = if v.len() == 8 {
                format!("{}T23:59:59", format_date(v))
            } else {
                match NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S") {
                    Ok(n) => n.format("%Y-%m-%dT%H:%M:%S").to_string(),
                    Err(_) => return part.to_string(),
                }
            };
            match instant(&local, tz) {
                Some(u) => format!("UNTIL={}", u.format("%Y%m%dT%H%M%SZ")),
                None => part.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Two times in Vistivka's form that are the same moment.
fn same_moment(a: &str, b: &str, tz: &str) -> bool {
    a == b || (instant(a, tz).is_some() && instant(a, tz) == instant(b, tz))
}

/// The occurrences of an event that overlap [from, to) (Unix ms), at most `cap`.
pub fn occurrences(e: &CalEvent, from: i64, to: i64, cap: usize) -> Vec<Occurrence> {
    let ms = |t: &str, tz: &str| instant(t, tz).map(|x| x.timestamp_millis());
    let (Some(s0), Some(e0)) = (ms(&e.start, &e.tz), ms(&e.end, &e.tz)) else {
        return vec![];
    };
    let length = (e0 - s0).max(0);
    let occ = |of: &str, start: i64, end: i64, summary: &str, location: &str| Occurrence {
        id: e.id.clone(),
        of: of.to_string(),
        cal: e.cal.clone(),
        summary: summary.to_string(),
        location: location.to_string(),
        all_day: e.all_day,
        start,
        end,
        repeats: !e.rrule.is_empty(),
        alarms: e.alarms.clone(),
    };
    let overlaps = |s: i64, en: i64| s < to && (en > from || (en == s && s >= from));
    if e.rrule.is_empty() {
        return if overlaps(s0, e0) {
            vec![occ("", s0, e0, &e.summary, &e.location)]
        } else {
            vec![]
        };
    }
    let tz = rtz(&e.tz, &e.start);
    let Some(dt0) = rdt(&e.start, &tz) else {
        return vec![];
    };
    let single = || {
        if overlaps(s0, e0) {
            vec![occ("", s0, e0, &e.summary, &e.location)]
        } else {
            vec![]
        }
    };
    let rule_text = until_utc(e.rrule.trim_start_matches("RRULE:"), &e.tz);
    // A rule we cannot read, or one that ends before it starts: the first occurrence alone.
    let Ok(rule) = rrule::RRule::<rrule::Unvalidated>::from_str(&rule_text) else {
        return single();
    };
    let Ok(set) = rule.build(dt0) else {
        return single();
    };
    let mut out = Vec::new();
    for d in set.into_iter().take(20_000) {
        let start = d.with_timezone(&Utc).timestamp_millis();
        if start >= to {
            break;
        }
        let key = key_of(&d, &e.start);
        if e.exdates.iter().any(|x| same_moment(x, &key, &e.tz)) {
            continue;
        }
        if let Some(m) = e.moved.iter().find(|m| same_moment(&m.of, &key, &e.tz)) {
            if m.cancelled {
                continue;
            }
            if let (Some(ms_), Some(me)) = (ms(&m.start, &e.tz), ms(&m.end, &e.tz)) {
                if overlaps(ms_, me) {
                    let summary = if m.summary.is_empty() {
                        &e.summary
                    } else {
                        &m.summary
                    };
                    let location = if m.location.is_empty() {
                        &e.location
                    } else {
                        &m.location
                    };
                    out.push(occ(&key, ms_, me, summary, location));
                }
            }
            continue;
        }
        if overlaps(start, start + length) {
            out.push(occ(&key, start, start + length, &e.summary, &e.location));
            if out.len() >= cap {
                break;
            }
        }
    }
    // Changed occurrences moved into the window from outside it.
    for m in e.moved.iter().filter(|m| !m.cancelled) {
        if out.iter().any(|o| same_moment(&o.of, &m.of, &e.tz)) {
            continue;
        }
        if let (Some(ms_), Some(me)) = (ms(&m.start, &e.tz), ms(&m.end, &e.tz)) {
            let of_ms = ms(&m.of, &e.tz).unwrap_or(ms_);
            if overlaps(ms_, me) && !(from..to).contains(&of_ms) {
                out.push(occ(
                    &m.of,
                    ms_,
                    me,
                    if m.summary.is_empty() {
                        &e.summary
                    } else {
                        &m.summary
                    },
                    &e.location,
                ));
            }
        }
    }
    out
}

// ---- writing -------------------------------------------------------------------------------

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

/// DTSTART-like property in iCalendar form.
fn prop_time(name: &str, t: &str, tz: &str) -> String {
    if t.len() == 10 {
        return format!("{name};VALUE=DATE:{}", t.replace('-', ""));
    }
    let compact = t.replace(['-', ':'], "");
    if t.ends_with('Z') || tz.is_empty() {
        // No zone: written as the moment itself (floating times are rare and fragile).
        if t.ends_with('Z') {
            return format!("{name}:{compact}");
        }
        let utc = instant(t, tz)
            .map(|u| u.format("%Y%m%dT%H%M%SZ").to_string())
            .unwrap_or(compact);
        return format!("{name}:{utc}");
    }
    format!("{name};TZID={tz}:{compact}")
}

/// The VTIMEZONE for an IANA zone, from this year's offsets (with its rule
/// for daylight saving time, if there is one).
pub fn vtimezone(tz: &str) -> Option<String> {
    let z = zone(tz)?;
    let year = Utc::now().year();
    let offset_at = |t: NaiveDateTime| z.offset_from_utc_datetime(&t).fix().local_minus_utc();
    // Changes of offset in this year, found by day, then by hour.
    let mut changes: Vec<(NaiveDateTime, i32, i32)> = Vec::new();
    let mut day = NaiveDate::from_ymd_opt(year, 1, 1)?.and_time(NaiveTime::MIN);
    let mut prev = offset_at(day);
    while day.year() == year {
        let next = day + Duration::days(1);
        let o = offset_at(next);
        if o != prev {
            let mut h = day;
            while offset_at(h + Duration::hours(1)) == prev {
                h += Duration::hours(1);
            }
            // The moment of change in UTC, as local time before it.
            let at = h + Duration::hours(1) + Duration::seconds(prev as i64);
            changes.push((at, prev, o));
            prev = o;
        }
        day = next;
    }
    let off = |s: i32| {
        format!(
            "{}{:02}{:02}",
            if s < 0 { '-' } else { '+' },
            s.abs() / 3600,
            s.abs() % 3600 / 60
        )
    };
    let mut out = format!("BEGIN:VTIMEZONE\r\nTZID:{}\r\n", z.name());
    if changes.is_empty() {
        let o = off(prev);
        out.push_str(&format!(
            "BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:{o}\r\nTZOFFSETTO:{o}\r\nEND:STANDARD\r\n"
        ));
    } else {
        let standard = changes.iter().map(|c| c.2).min().unwrap_or(prev);
        for (at, from, to) in &changes {
            let kind = if *to == standard {
                "STANDARD"
            } else {
                "DAYLIGHT"
            };
            let (m, d) = (at.month(), at.day());
            let last = NaiveDate::from_ymd_opt(year, m % 12 + 1, 1)
                .map(|n| {
                    if m == 12 {
                        31
                    } else {
                        (n - Duration::days(1)).day()
                    }
                })
                .unwrap_or(28);
            let nth = if d + 7 > last {
                -1
            } else {
                (d as i32 - 1) / 7 + 1
            };
            let wd = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                [at.weekday().num_days_from_monday() as usize];
            let start1970 = nth_weekday(1970, m, at.weekday(), nth)
                .map(|d| d.and_time(at.time()).format("%Y%m%dT%H%M%S").to_string())
                .unwrap_or_else(|| at.format("%Y%m%dT%H%M%S").to_string());
            out.push_str(&format!(
                "BEGIN:{kind}\r\nDTSTART:{start1970}\r\nRRULE:FREQ=YEARLY;BYMONTH={m};BYDAY={nth}{wd}\r\nTZOFFSETFROM:{}\r\nTZOFFSETTO:{}\r\nEND:{kind}\r\n",
                off(*from),
                off(*to)
            ));
        }
    }
    out.push_str("END:VTIMEZONE\r\n");
    Some(out)
}

fn nth_weekday(year: i32, month: u32, wd: Weekday, n: i32) -> Option<NaiveDate> {
    if n > 0 {
        NaiveDate::from_weekday_of_month_opt(year, month, wd, n as u8)
    } else {
        let next = if month == 12 {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)?
        } else {
            NaiveDate::from_ymd_opt(year, month + 1, 1)?
        };
        let mut d = next - Duration::days(1);
        while d.weekday() != wd {
            d -= Duration::days(1);
        }
        Some(d)
    }
}

fn attendee_line(kind: &str, a: &Attendee) -> String {
    let mut l = kind.to_string();
    if !a.name.is_empty() {
        l.push_str(&format!(";CN=\"{}\"", a.name.replace('"', "'")));
    }
    if kind == "ATTENDEE" && !a.status.is_empty() {
        l.push_str(&format!(";PARTSTAT={}", a.status.to_uppercase()));
    }
    l.push_str(&format!(":mailto:{}", a.email));
    l
}

/// The properties of an event Vistivka writes itself; any other line of the
/// server's copy (categories, conference links, X-…) is carried over.
const OWN: [&str; 17] = [
    "UID",
    "DTSTAMP",
    "LAST-MODIFIED",
    "SEQUENCE",
    "SUMMARY",
    "DTSTART",
    "DTEND",
    "DURATION",
    "RRULE",
    "EXDATE",
    "LOCATION",
    "DESCRIPTION",
    "URL",
    "STATUS",
    "ORGANIZER",
    "ATTENDEE",
    "RECURRENCE-ID",
];

/// What the server's copy of this event had besides what Vistivka writes, as it was.
fn kept_lines(old: Option<&Comp>, uid: &str) -> String {
    let Some(master) = old.and_then(|c| {
        c.subs.iter().find(|s| {
            s.name == "VEVENT" && s.get("RECURRENCE-ID").is_none() && s.text("UID") == uid
        })
    }) else {
        return String::new();
    };
    let mut out = String::new();
    for p in master
        .props
        .iter()
        .filter(|p| !OWN.contains(&p.name.as_str()))
    {
        out.push_str(&fold(&p.raw));
    }
    // Reminders are written from `alarms`; anything else inside is kept.
    for s in master.subs.iter().filter(|s| s.name != "VALARM") {
        out.push_str(&write_comp(s));
    }
    out
}

/// The master VEVENT for `e`, as text; `kept`: the old copy's other lines.
fn vevent(e: &CalEvent, now: &str, kept: &str) -> String {
    let mut l: Vec<String> = vec![
        "BEGIN:VEVENT".into(),
        format!("UID:{}", e.uid),
        format!("DTSTAMP:{now}"),
        format!("LAST-MODIFIED:{now}"),
        format!("SEQUENCE:{}", e.sequence),
        format!("SUMMARY:{}", escape(&e.summary)),
        prop_time("DTSTART", &e.start, &e.tz),
        prop_time("DTEND", &e.end, &e.tz),
    ];
    if !e.rrule.is_empty() {
        l.push(format!("RRULE:{}", e.rrule.trim_start_matches("RRULE:")));
    }
    for x in &e.exdates {
        l.push(prop_time("EXDATE", x, &e.tz));
    }
    for (k, v) in [
        ("LOCATION", &e.location),
        ("DESCRIPTION", &e.description),
        ("URL", &e.url),
    ] {
        if !v.is_empty() {
            l.push(format!(
                "{k}:{}",
                if k == "URL" { v.clone() } else { escape(v) }
            ));
        }
    }
    if !e.status.is_empty() {
        l.push(format!("STATUS:{}", e.status.to_uppercase()));
    }
    if let Some(o) = &e.organizer {
        l.push(attendee_line("ORGANIZER", o));
    }
    for a in &e.attendees {
        l.push(attendee_line("ATTENDEE", a));
    }
    for m in &e.alarms {
        l.push("BEGIN:VALARM".into());
        l.push("ACTION:DISPLAY".into());
        l.push(format!("DESCRIPTION:{}", escape(&e.summary)));
        l.push(if *m == 0 {
            "TRIGGER:PT0S".into()
        } else {
            format!("TRIGGER:-PT{m}M")
        });
        l.push("END:VALARM".into());
    }
    let mut out: String = l.iter().map(|x| fold(x)).collect();
    out.push_str(kept);
    out.push_str("END:VEVENT\r\n");
    out
}

/// The whole calendar object for `e`: its time zone, the event, and what the
/// server's copy had besides (changed occurrences, other time zones).
pub fn write(e: &CalEvent) -> String {
    let now = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Vistivka//Calendar//EN\r\nCALSCALE:GREGORIAN\r\n");
    let old = parse(&e.ics);
    let old_cal = old.iter().find(|c| c.name == "VCALENDAR");
    let mut zones_written: Vec<String> = Vec::new();
    if let Some(c) = old_cal {
        for z in c.subs.iter().filter(|s| s.name == "VTIMEZONE") {
            zones_written.push(z.text("TZID"));
            out.push_str(&write_comp(z));
        }
    }
    let needs_zone = !e.tz.is_empty() && e.start.len() > 10 && !e.start.ends_with('Z');
    if needs_zone
        && !zones_written
            .iter()
            .any(|z| zone(z).map(|x| x.name().to_string()) == Some(e.tz.clone()))
    {
        if let Some(z) = vtimezone(&e.tz) {
            out.push_str(&z);
        }
    }
    out.push_str(&vevent(e, &now, &kept_lines(old_cal, &e.uid)));
    // Changed occurrences of this event, as the server had them.
    if let Some(c) = old_cal {
        for v in c
            .subs
            .iter()
            .filter(|s| s.name == "VEVENT" && s.get("RECURRENCE-ID").is_some())
        {
            if !e.rrule.is_empty() {
                out.push_str(&write_comp(v));
            }
        }
    }
    out.push_str("END:VCALENDAR\r\n");
    out
}

fn write_comp(c: &Comp) -> String {
    let mut out = fold(&format!("BEGIN:{}", c.name));
    for p in &c.props {
        out.push_str(&fold(&p.raw));
    }
    for s in &c.subs {
        out.push_str(&write_comp(s));
    }
    out.push_str(&fold(&format!("END:{}", c.name)));
    out
}

/// An invitation's METHOD (REQUEST, CANCEL, REPLY…), upper case.
pub fn method(text: &str) -> String {
    parse(text)
        .iter()
        .find(|c| c.name == "VCALENDAR")
        .and_then(|c| c.get("METHOD"))
        .map(|p| p.value.trim().to_uppercase())
        .unwrap_or_default()
}

/// The answer to an invitation (iTIP REPLY) from `me` with `status`
/// (accepted / declined / tentative).
pub fn reply(e: &CalEvent, me: &Attendee, status: &str) -> String {
    let now = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let a = Attendee {
        status: status.to_string(),
        ..me.clone()
    };
    let mut l: Vec<String> = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//Vistivka//Calendar//EN".into(),
        "METHOD:REPLY".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:{}", e.uid),
        format!("DTSTAMP:{now}"),
        format!("SEQUENCE:{}", e.sequence),
        prop_time("DTSTART", &e.start, &e.tz),
        prop_time("DTEND", &e.end, &e.tz),
        format!("SUMMARY:{}", escape(&e.summary)),
    ];
    if let Some(o) = &e.organizer {
        l.push(attendee_line("ORGANIZER", o));
    }
    l.push(attendee_line("ATTENDEE", &a));
    l.push("END:VEVENT".into());
    l.push("END:VCALENDAR".into());
    // A zone named but not described: UTC times instead keep it simple.
    let mut text: String = l.iter().map(|x| fold(x)).collect();
    if !e.tz.is_empty() && e.start.len() > 10 {
        if let Some(z) = vtimezone(&e.tz) {
            text = text.replacen("METHOD:REPLY\r\n", &format!("METHOD:REPLY\r\n{z}"), 1);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Kyiv\r\nBEGIN:STANDARD\r\nDTSTART:19701025T040000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0200\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:w1\r\nDTSTART;TZID=Europe/Kyiv:20261005T100000\r\nDTEND;TZID=Europe/Kyiv:20261005T110000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=6\r\nEXDATE;TZID=Europe/Kyiv:20261012T100000\r\nSUMMARY:Planning\\, weekly\r\nLOCATION:Room 1\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nX-CUSTOM:keep me\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:w1\r\nRECURRENCE-ID;TZID=Europe/Kyiv:20261019T100000\r\nDTSTART;TZID=Europe/Kyiv:20261020T150000\r\nDTEND;TZID=Europe/Kyiv:20261020T160000\r\nSUMMARY:Planning (moved)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn ms(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
    }

    #[test]
    fn reads_a_repeating_event() {
        let e = &events(WEEKLY)[0];
        assert_eq!(e.summary, "Planning, weekly");
        assert_eq!(
            (e.start.as_str(), e.tz.as_str()),
            ("2026-10-05T10:00:00", "Europe/Kyiv")
        );
        assert_eq!(e.alarms, vec![15]);
        assert_eq!(e.exdates, vec!["2026-10-12T10:00:00".to_string()]);
        assert_eq!(e.moved.len(), 1);
        let o = occurrences(
            e,
            ms("2026-10-01T00:00:00Z"),
            ms("2026-12-01T00:00:00Z"),
            100,
        );
        let starts: Vec<i64> = o.iter().map(|x| x.start).collect();
        // 5 Oct, (12 Oct taken out), 19 Oct moved to 20 Oct 15:00, 26 Oct after the clocks
        // went back (still 10:00 in Kyiv), 2 and 9 Nov.
        assert_eq!(
            starts,
            vec![
                ms("2026-10-05T07:00:00Z"),
                ms("2026-10-20T12:00:00Z"),
                ms("2026-10-26T08:00:00Z"),
                ms("2026-11-02T08:00:00Z"),
                ms("2026-11-09T08:00:00Z"),
            ]
        );
        assert_eq!(o[1].summary, "Planning (moved)");
        assert_eq!(o[0].end - o[0].start, 3_600_000);
    }

    #[test]
    fn writes_back_keeping_the_rest() {
        let mut e = events(WEEKLY).remove(0);
        e.summary = "Planning; renamed".into();
        let text = write(&e);
        assert!(text.contains("SUMMARY:Planning\\; renamed\r\n"));
        assert!(
            text.contains("X-CUSTOM:keep me\r\nEND:VEVENT"),
            "a line Vistivka does not write is kept"
        );
        assert_eq!(
            text.matches("TRIGGER:").count(),
            1,
            "the reminder written once"
        );
        assert!(
            text.contains("RECURRENCE-ID;TZID=Europe/Kyiv:20261019T100000"),
            "the moved occurrence stays"
        );
        assert_eq!(
            text.matches("BEGIN:VTIMEZONE").count(),
            1,
            "the server's zone, not a second one"
        );
        let again = &events(&text)[0];
        assert_eq!(again.summary, "Planning; renamed");
        assert_eq!(again.rrule, e.rrule);
        assert_eq!(again.exdates, e.exdates);
        assert_eq!(again.alarms, vec![15]);
        assert_eq!(again.moved.len(), 1);
    }

    #[test]
    fn days_utc_and_zones() {
        let t = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:d\nDTSTART;VALUE=DATE:20261224\nDTEND;VALUE=DATE:20261226\nSUMMARY:Holidays\nRRULE:FREQ=YEARLY\nEND:VEVENT\nBEGIN:VEVENT\nUID:u\nDTSTART:20261211T080000Z\nDURATION:PT1H30M\nSUMMARY:Call\nEND:VEVENT\nBEGIN:VEVENT\nUID:o\nDTSTART;TZID=FLE Standard Time:20261211T090000\nDTEND;TZID=FLE Standard Time:20261211T100000\nSUMMARY:Outlook\nEND:VEVENT\nEND:VCALENDAR\n";
        let all = events(t);
        assert!(all[0].all_day && all[0].start == "2026-12-24" && all[0].end == "2026-12-26");
        assert_eq!(
            occurrences(
                &all[0],
                ms("2027-01-01T00:00:00Z"),
                ms("2028-01-01T00:00:00Z"),
                10
            )
            .len(),
            1
        );
        assert_eq!(all[1].end, "2026-12-11T09:30:00Z");
        assert_eq!(all[2].tz, "Europe/Kyiv");
        assert_eq!(
            instant(&all[2].start, &all[2].tz)
                .unwrap()
                .timestamp_millis(),
            ms("2026-12-11T07:00:00Z")
        );
    }

    #[test]
    fn makes_a_time_zone() {
        let z = vtimezone("Europe/Kyiv").unwrap();
        assert!(
            z.contains("BEGIN:DAYLIGHT")
                && z.contains("BYMONTH=3;BYDAY=-1SU")
                && z.contains("TZOFFSETTO:+0300")
        );
        assert!(
            z.contains("BEGIN:STANDARD")
                && z.contains("BYMONTH=10;BYDAY=-1SU")
                && z.contains("TZOFFSETTO:+0200")
        );
        let tokyo = vtimezone("Asia/Tokyo").unwrap();
        assert!(tokyo.contains("TZOFFSETTO:+0900") && !tokyo.contains("DAYLIGHT"));
        assert_eq!(duration("-PT15M"), Some(-900));
        assert_eq!(duration("P1DT2H"), Some(93600));
        assert_eq!(duration("P1W"), Some(604800));
    }

    #[test]
    fn until_in_local_time_or_as_a_date() {
        let mut e = CalEvent {
            start: "2026-12-01T09:00:00".into(),
            end: "2026-12-01T10:00:00".into(),
            tz: "Europe/Kyiv".into(),
            rrule: "FREQ=DAILY;UNTIL=20261203T090000".into(),
            ..Default::default()
        };
        let all = |e: &CalEvent| {
            occurrences(
                e,
                ms("2026-11-01T00:00:00Z"),
                ms("2027-01-01T00:00:00Z"),
                100,
            )
            .len()
        };
        assert_eq!(all(&e), 3, "UNTIL is inclusive, read in the event's zone");
        e.rrule = "FREQ=DAILY;UNTIL=20261204".into();
        assert_eq!(all(&e), 4);
        e.rrule = "FREQ=DAILY;UNTIL=20261101T000000Z".into();
        assert_eq!(
            all(&e),
            1,
            "a rule ending before it starts: the event itself"
        );
        let day = CalEvent {
            start: "2026-12-01".into(),
            end: "2026-12-02".into(),
            all_day: true,
            rrule: "FREQ=WEEKLY;UNTIL=20261215".into(),
            ..Default::default()
        };
        assert_eq!(all(&day), 3);
    }

    #[test]
    fn answers_an_invitation() {
        let inv = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:inv-1\r\nSEQUENCE:2\r\nDTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nSUMMARY:Review\r\nORGANIZER;CN=Boss:mailto:boss@corp.example\r\nATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:mailto:me@x.example\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(method(inv), "REQUEST");
        let e = &events(inv)[0];
        assert_eq!(e.organizer.as_ref().unwrap().email, "boss@corp.example");
        assert_eq!(e.attendees[0].status, "needs-action");
        let r = reply(e, &e.attendees[0], "accepted");
        assert!(
            r.contains("METHOD:REPLY")
                && r.contains("PARTSTAT=ACCEPTED")
                && r.contains("SEQUENCE:2")
        );
        assert!(r.contains("ORGANIZER;CN=\"Boss\":mailto:boss@corp.example"));
    }
}
