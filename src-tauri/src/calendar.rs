//! Calendars: one kept here and CalDAV ones, in the data folder's
//! config/calendar.json (so they travel with the data folder). CalDAV ones are
//! synced every so often and right after a change here; reminders become
//! desktop notifications; invitations in mail can be answered.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::datafile::DataFile;
use crate::dav::{self, Dav, Found, Kind, Put};
use crate::ics::{self, Attendee, CalEvent, Occurrence};
use crate::models::CalendarInfo;
use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub const FILE: &str = "calendar.json";
/// The calendar kept only here (and in the data folder).
pub const LOCAL: &str = "local";
const EVERY: Duration = Duration::from_secs(15 * 60);
/// How far back CalDAV events are fetched.
const PAST_DAYS: i64 = 400;
const COLORS: [&str; 8] = [
    "#3b82f6", "#22c55e", "#f97316", "#a855f7", "#ef4444", "#14b8a6", "#eab308", "#ec4899",
];

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalFile {
    pub calendars: Vec<CalendarInfo>,
    pub events: Vec<CalEvent>,
    /// Deleted here, still to delete on the server.
    pub gone: Vec<Gone>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Gone {
    pub cal: String,
    pub href: String,
    pub etag: String,
}

pub struct Calendars {
    file: DataFile<CalFile>,
    syncing: tokio::sync::Mutex<()>,
    /// Reminders already shown: "id|occurrence start|minutes".
    fired: Mutex<HashSet<String>>,
}

impl Default for Calendars {
    fn default() -> Self {
        Self {
            file: DataFile::default(),
            syncing: tokio::sync::Mutex::new(()),
            fired: Mutex::new(HashSet::new()),
        }
    }
}

fn path(state: &AppState) -> PathBuf {
    state.store.config_file(FILE)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn changed(app: &AppHandle) {
    let _ = app.emit("calendar-changed", ());
}

/// The local calendar is always there (its name "" is shown translated).
fn with_local(mut list: Vec<CalendarInfo>) -> Vec<CalendarInfo> {
    if !list.iter().any(|c| c.id == LOCAL) {
        list.insert(
            0,
            CalendarInfo {
                id: LOCAL.into(),
                color: COLORS[0].into(),
                ..Default::default()
            },
        );
    }
    list
}

impl Calendars {
    pub fn read<R>(&self, path: &Path, f: impl FnOnce(&CalFile) -> R) -> R {
        self.file.read(path, f)
    }

    pub fn change<R>(&self, path: &Path, f: impl FnOnce(&mut CalFile) -> R) -> Result<R> {
        self.file.change(path, |c| {
            c.calendars = with_local(std::mem::take(&mut c.calendars));
            f(c)
        })
    }

    pub fn search(&self, path: &Path, q: &str, now: i64, limit: usize) -> Vec<Occurrence> {
        const YEARS: i64 = 5 * 366 * 86_400_000;
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return vec![];
        }
        self.read(path, |f| {
            let cals = with_local(f.calendars.clone());
            let shown: HashSet<&str> = cals
                .iter()
                .filter(|c| !c.hidden)
                .map(|c| c.id.as_str())
                .collect();
            let (mut coming, mut past): (Vec<Occurrence>, Vec<Occurrence>) = (vec![], vec![]);
            for e in &f.events {
                if !shown.contains(e.cal.as_str()) || e.status == "cancelled" {
                    continue;
                }
                let text = format!("{} {} {}", e.summary, e.location, e.description).to_lowercase();
                if !words.iter().all(|w| text.contains(w.as_str())) {
                    continue;
                }
                if let Some(o) = ics::occurrences(e, now, now + YEARS, 1).into_iter().next() {
                    coming.push(o);
                } else if let Some(o) = ics::occurrences(e, now - YEARS, now, 5000).pop() {
                    past.push(o);
                }
            }
            coming.sort_by_key(|o| o.start);
            past.sort_by_key(|o| std::cmp::Reverse(o.start));
            coming.into_iter().chain(past).take(limit).collect()
        })
    }

    /// Occurrences of the shown calendars' events in [from, to).
    pub fn range(&self, path: &Path, from: i64, to: i64, all: bool) -> Vec<Occurrence> {
        self.read(path, |f| {
            let cals = with_local(f.calendars.clone());
            let shown: HashSet<&str> = cals
                .iter()
                .filter(|c| all || !c.hidden)
                .map(|c| c.id.as_str())
                .collect();
            let mut out: Vec<Occurrence> = f
                .events
                .iter()
                .filter(|e| shown.contains(e.cal.as_str()) && e.status != "cancelled")
                .flat_map(|e| ics::occurrences(e, from, to, 2000))
                .collect();
            out.sort_by_key(|o| (o.start, !o.all_day));
            out
        })
    }
}

// ---- commands ---------------------------------------------------------------------------

#[tauri::command]
pub fn calendar_list(state: State<'_, AppState>) -> Vec<CalendarInfo> {
    state
        .calendars
        .read(&path(&state), |f| with_local(f.calendars.clone()))
}

/// What the calendar views show: occurrences in [from, to) (Unix ms).
#[tauri::command]
pub fn calendar_range(state: State<'_, AppState>, from: i64, to: i64) -> Vec<Occurrence> {
    state.calendars.range(&path(&state), from, to, false)
}

/// Events whose title, place or notes have all the words of `q`, each at its
/// next occurrence (or its last one, if all are past): coming ones first.
#[tauri::command]
pub fn calendar_search(state: State<'_, AppState>, q: String, limit: u32) -> Vec<Occurrence> {
    state
        .calendars
        .search(&path(&state), &q, now(), limit as usize)
}

/// An event for the editor, with its first start and end as moments (Unix ms).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventView {
    #[serde(flatten)]
    pub event: CalEvent,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

#[tauri::command]
pub fn event_get(state: State<'_, AppState>, id: String) -> CmdResult<EventView> {
    let e = state
        .calendars
        .read(&path(&state), |f| {
            f.events.iter().find(|e| e.id == id).cloned()
        })
        .ok_or_else(|| "not found".to_string())?;
    let ms = |t: &str| ics::instant(t, &e.tz).map(|x| x.timestamp_millis());
    Ok(EventView {
        start_ms: ms(&e.start),
        end_ms: ms(&e.end),
        event: CalEvent {
            ics: String::new(),
            ..e
        },
    })
}

fn writable(f: &CalFile, cal: &str) -> Result<(), String> {
    if cal == LOCAL {
        return Ok(());
    }
    match f.calendars.iter().find(|c| c.id == cal) {
        None => Err("no such calendar".into()),
        Some(c) if c.read_only => Err("read-only".into()),
        Some(_) => Ok(()),
    }
}

/// Add an event, or save changes to one (the whole series of a repeating one).
#[tauri::command]
pub fn event_save(
    app: AppHandle,
    state: State<'_, AppState>,
    event: CalEvent,
) -> CmdResult<CalEvent> {
    let mut e = event;
    e.summary = e.summary.trim().to_string();
    e.location = e.location.trim().to_string();
    e.description = e.description.trim_end().to_string();
    if e.cal.is_empty() {
        e.cal = LOCAL.into();
    }
    if ics::instant(&e.start, &e.tz).is_none() || ics::instant(&e.end, &e.tz).is_none() {
        return Err("bad-time".into());
    }
    if ics::instant(&e.end, &e.tz) < ics::instant(&e.start, &e.tz) {
        e.end = e.start.clone();
    }
    e.alarms.sort_unstable();
    e.alarms.dedup();
    let saved = state
        .calendars
        .change(&path(&state), |f| -> Result<CalEvent, String> {
            writable(f, &e.cal)?;
            e.updated = now();
            match f
                .events
                .iter()
                .position(|x| x.id == e.id && !e.id.is_empty())
            {
                Some(i) => {
                    let old = f.events[i].clone();
                    writable(f, &old.cal)?;
                    if old.cal != e.cal {
                        if !old.href.is_empty() {
                            f.gone.push(Gone {
                                cal: old.cal.clone(),
                                href: old.href.clone(),
                                etag: old.etag.clone(),
                            });
                        }
                        e.href.clear();
                        e.etag.clear();
                    } else {
                        e.href = old.href;
                        e.etag = old.etag;
                    }
                    e.uid = old.uid;
                    e.ics = old.ics;
                    e.organizer = e.organizer.or(old.organizer);
                    // Others see the change as a new version.
                    e.sequence = old.sequence + 1;
                    e.dirty = e.cal != LOCAL;
                    f.events[i] = e.clone();
                }
                None => {
                    e.id = uuid::Uuid::new_v4().to_string();
                    e.uid = format!("{}@vistivka", e.id);
                    e.href.clear();
                    e.etag.clear();
                    e.ics.clear();
                    e.dirty = e.cal != LOCAL;
                    f.events.push(e.clone());
                }
            }
            Ok(e.clone())
        })
        .map_err(err)??;
    changed(&app);
    if saved.dirty {
        spawn_sync(&app, Some(saved.cal.clone()));
    }
    Ok(CalEvent {
        ics: String::new(),
        ..saved
    })
}

/// Delete an event; with `of`, only that occurrence of a repeating one.
#[tauri::command]
pub fn event_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    of: Option<String>,
) -> CmdResult<()> {
    let cal = state
        .calendars
        .change(&path(&state), |f| -> Result<Option<String>, String> {
            let Some(i) = f.events.iter().position(|e| e.id == id) else {
                return Ok(None);
            };
            writable(f, &f.events[i].cal.clone())?;
            let e = &mut f.events[i];
            match of.filter(|o| !o.is_empty() && !e.rrule.is_empty()) {
                Some(o) => {
                    e.moved.retain(|m| m.of != o);
                    e.exdates.push(o);
                    e.sequence += 1;
                    e.updated = now();
                    e.dirty = e.cal != LOCAL;
                    Ok(e.dirty.then(|| e.cal.clone()))
                }
                None => {
                    let e = f.events.remove(i);
                    if e.cal != LOCAL && !e.href.is_empty() {
                        f.gone.push(Gone {
                            cal: e.cal.clone(),
                            href: e.href,
                            etag: e.etag,
                        });
                        return Ok(Some(e.cal));
                    }
                    Ok(None)
                }
            }
        })
        .map_err(err)??;
    changed(&app);
    if let Some(c) = cal {
        spawn_sync(&app, Some(c));
    }
    Ok(())
}

/// Name, color, shown or not (for CalDAV ones, as seen here only).
#[tauri::command]
pub fn calendar_set(
    app: AppHandle,
    state: State<'_, AppState>,
    calendar: CalendarInfo,
) -> CmdResult<Vec<CalendarInfo>> {
    let list = state
        .calendars
        .change(&path(&state), |f| {
            if let Some(c) = f.calendars.iter_mut().find(|c| c.id == calendar.id) {
                c.name = calendar.name.trim().to_string();
                c.color = calendar.color.clone();
                c.hidden = calendar.hidden;
            }
            f.calendars.clone()
        })
        .map_err(err)?;
    changed(&app);
    Ok(list)
}

#[derive(Serialize)]
pub struct Imported {
    pub added: usize,
    pub updated: usize,
}

/// Events from an .ics file (picked here when `file` is None) into a calendar.
#[tauri::command]
pub async fn calendar_import(
    app: AppHandle,
    state: State<'_, AppState>,
    file: Option<String>,
    cal: String,
) -> CmdResult<Option<Imported>> {
    let file = match file {
        Some(f) => PathBuf::from(f),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter("iCalendar", &["ics", "ical", "ifb", "icalendar"])
                .pick_file(move |p| {
                    let _ = tx.send(p);
                });
            match rx.await.ok().flatten() {
                Some(p) => p.into_path().map_err(err)?,
                None => return Ok(None),
            }
        }
    };
    let bytes = tokio::fs::read(&file).await.map_err(err)?;
    let found = ics::events(&String::from_utf8_lossy(&bytes));
    if found.is_empty() {
        return Err("no-events".into());
    }
    let cal = if cal.is_empty() {
        LOCAL.to_string()
    } else {
        cal
    };
    let r = add_events(&state, &cal, found).map_err(err)??;
    changed(&app);
    if cal != LOCAL {
        spawn_sync(&app, Some(cal));
    }
    Ok(Some(r))
}

/// Put events into a calendar: the same UID replaces what is there.
fn add_events(
    state: &AppState,
    cal: &str,
    found: Vec<CalEvent>,
) -> Result<Result<Imported, String>> {
    state.calendars.change(&path(state), |f| {
        writable(f, cal)?;
        let (mut added, mut updated) = (0, 0);
        let t = now();
        for mut e in found {
            e.cal = cal.to_string();
            e.updated = t;
            e.dirty = cal != LOCAL;
            if e.uid.is_empty() {
                e.uid = format!("{}@vistivka", uuid::Uuid::new_v4());
            }
            match f.events.iter_mut().find(|x| x.cal == cal && x.uid == e.uid) {
                Some(x) => {
                    e.id = x.id.clone();
                    e.href = x.href.clone();
                    e.etag = x.etag.clone();
                    if !x.href.is_empty() {
                        e.ics = x.ics.clone();
                    }
                    *x = e;
                    updated += 1;
                }
                None => {
                    e.id = uuid::Uuid::new_v4().to_string();
                    if cal != LOCAL {
                        // Written afresh: only this event goes to the server.
                        e.ics = String::new();
                    }
                    f.events.push(e);
                    added += 1;
                }
            }
        }
        Ok(Imported { added, updated })
    })
}

/// Events (a calendar's, or every one) into an .ics file.
#[tauri::command]
pub async fn calendar_export(
    app: AppHandle,
    state: State<'_, AppState>,
    file: Option<String>,
    cal: Option<String>,
) -> CmdResult<Option<usize>> {
    let events: Vec<CalEvent> = state.calendars.read(&path(&state), |f| {
        f.events
            .iter()
            .filter(|e| cal.as_ref().is_none_or(|c| &e.cal == c))
            .cloned()
            .collect()
    });
    let file = match file {
        Some(f) => PathBuf::from(f),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut dialog = app
                .dialog()
                .file()
                .add_filter("iCalendar", &["ics"])
                .set_file_name("calendar.ics");
            if let Ok(dir) = app.path().document_dir() {
                dialog = dialog.set_directory(dir);
            }
            dialog.save_file(move |p| {
                let _ = tx.send(p);
            });
            match rx.await.ok().flatten() {
                Some(p) => p.into_path().map_err(err)?,
                None => return Ok(None),
            }
        }
    };
    // One VCALENDAR with every event (and the zones they need).
    let mut zones: Vec<String> = Vec::new();
    let mut body = String::new();
    for e in &events {
        let one = ics::write(e);
        for c in ics::parse(&one) {
            for s in c.subs {
                let text = comp_text(&s);
                if s.name == "VTIMEZONE" {
                    if !zones.contains(&text) {
                        zones.push(text);
                    }
                } else {
                    body.push_str(&text);
                }
            }
        }
    }
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Vistivka//Calendar//EN\r\nCALSCALE:GREGORIAN\r\n{}{}END:VCALENDAR\r\n",
        zones.concat(),
        body
    );
    tokio::fs::write(&file, text).await.map_err(err)?;
    Ok(Some(events.len()))
}

fn comp_text(c: &ics::Comp) -> String {
    let mut out = format!("BEGIN:{}\r\n", c.name);
    for p in &c.props {
        out.push_str(&p.raw);
        out.push_str("\r\n");
    }
    for s in &c.subs {
        out.push_str(&comp_text(s));
    }
    out.push_str(&format!("END:{}\r\n", c.name));
    out
}

// ---- invitations ---------------------------------------------------------------------------

/// An invitation in a letter.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    /// REQUEST, CANCEL, REPLY, PUBLISH…
    pub method: String,
    pub event: CalEvent,
    /// The user among those invited, with their answer so far.
    pub me: Option<Attendee>,
    /// The event as it is in a calendar here, if it is.
    pub saved: Option<CalEvent>,
    /// Occurrences of other events at the same time.
    pub clashes: Vec<Occurrence>,
    /// Its (first) start and end, Unix ms.
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

async fn invite_text(state: &AppState, message_id: i64) -> Result<Option<(String, String)>> {
    let s = state
        .db
        .summary(message_id)?
        .ok_or_else(|| anyhow!("message not found"))?;
    let raw = crate::commands::fetch_raw(state, &s.account_id, &s.folder, s.uid).await?;
    let account = state.store.account(&s.account_id)?;
    Ok(crate::mailparse::calendar_part(&raw).map(|t| (t, account.email)))
}

#[tauri::command]
pub async fn invite_get(state: State<'_, AppState>, message_id: i64) -> CmdResult<Option<Invite>> {
    let Some((text, email)) = invite_text(&state, message_id).await.map_err(err)? else {
        return Ok(None);
    };
    let Some(event) = ics::events(&text).into_iter().next() else {
        return Ok(None);
    };
    let me = event
        .attendees
        .iter()
        .find(|a| a.email.eq_ignore_ascii_case(&email))
        .cloned();
    let p = path(&state);
    let saved = state.calendars.read(&p, |f| {
        f.events.iter().find(|e| e.uid == event.uid).cloned()
    });
    let start_ms = ics::instant(&event.start, &event.tz).map(|x| x.timestamp_millis());
    let end_ms = ics::instant(&event.end, &event.tz).map(|x| x.timestamp_millis());
    let (from, to) = match (start_ms, end_ms) {
        (Some(a), Some(b)) => (a, b.max(a + 1)),
        _ => (0, 0),
    };
    let clashes = state
        .calendars
        .range(&p, from, to, false)
        .into_iter()
        .filter(|o| !o.all_day && Some(&o.id) != saved.as_ref().map(|s| &s.id))
        .take(5)
        .collect();
    Ok(Some(Invite {
        method: ics::method(&text),
        event: CalEvent {
            ics: String::new(),
            ..event
        },
        me,
        saved: saved.map(|e| CalEvent {
            ics: String::new(),
            ..e
        }),
        clashes,
        start_ms,
        end_ms,
    }))
}

/// Answer an invitation: put it into a calendar with the answer (a
/// cancellation takes it out) and, with `reply`, tell the organizer.
#[tauri::command]
pub async fn invite_answer(
    app: AppHandle,
    state: State<'_, AppState>,
    message_id: i64,
    status: String,
    cal: String,
    reply: bool,
) -> CmdResult<Option<CalEvent>> {
    let (text, email) = invite_text(&state, message_id)
        .await
        .map_err(err)?
        .ok_or("no invitation in this letter")?;
    let mut event = ics::events(&text).into_iter().next().ok_or("no event")?;
    let method = ics::method(&text);
    let p = path(&state);
    if method == "CANCEL" || status == "remove" {
        let id = state.calendars.read(&p, |f| {
            f.events
                .iter()
                .find(|e| e.uid == event.uid)
                .map(|e| e.id.clone())
        });
        if let Some(id) = id {
            event_delete(app.clone(), state.clone(), id, None)?;
        }
        return Ok(None);
    }
    let me = event
        .attendees
        .iter_mut()
        .find(|a| a.email.eq_ignore_ascii_case(&email));
    let me = match me {
        Some(a) => {
            a.status = status.clone();
            a.clone()
        }
        None => Attendee {
            email: email.clone(),
            status: status.clone(),
            ..Default::default()
        },
    };
    if status != "declined" {
        let cal = if cal.is_empty() {
            LOCAL.to_string()
        } else {
            cal
        };
        add_events(&state, &cal, vec![event.clone()]).map_err(err)??;
        changed(&app);
        if cal != LOCAL {
            spawn_sync(&app, Some(cal));
        }
    } else {
        // Declined: not in the calendar.
        let id = state.calendars.read(&p, |f| {
            f.events
                .iter()
                .find(|e| e.uid == event.uid)
                .map(|e| e.id.clone())
        });
        if let Some(id) = id {
            event_delete(app.clone(), state.clone(), id, None)?;
        }
    }
    if reply && method == "REQUEST" {
        if let Some(org) = event.organizer.clone().filter(|o| !o.email.is_empty()) {
            let s = state
                .db
                .summary(message_id)
                .map_err(err)?
                .ok_or("message not found")?;
            let body = ics::reply(&event, &me, &status);
            send_reply(
                &app,
                &state,
                &s.account_id,
                &org,
                &event.summary,
                &status,
                body,
            )
            .await
            .map_err(|e| format!("{e:#}"))?;
        }
    }
    let saved = state.calendars.read(&p, |f| {
        f.events.iter().find(|e| e.uid == event.uid).cloned()
    });
    Ok(saved.map(|e| CalEvent {
        ics: String::new(),
        ..e
    }))
}

/// The answer goes to the organizer as a calendar letter (or to the outbox
/// when the server is out of reach).
async fn send_reply(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
    org: &Attendee,
    summary: &str,
    status: &str,
    body: String,
) -> Result<()> {
    use crate::i18n::t;
    let account = state.store.account(account_id)?;
    let auth = state.auth(&account)?;
    let lang = state.lang.read().unwrap().clone();
    let answer = t(
        &lang,
        match status {
            "accepted" => "calAccepted",
            "declined" => "calDeclined",
            _ => "calTentative",
        },
    );
    let summary = if summary.is_empty() {
        t(&lang, "calNoTitle")
    } else {
        summary
    };
    let me = if account.display_name.is_empty() {
        account.email.clone()
    } else {
        account.display_name.clone()
    };
    let text = t(&lang, "calReplyText")
        .replace("{name}", &me)
        .replace("{summary}", summary)
        .replace("{answer}", &answer.to_lowercase());
    let to = lettre::message::Mailbox::new(
        Some(org.name.clone()).filter(|n| !n.is_empty()),
        org.email
            .parse()
            .map_err(|e| anyhow!("{}: {e}", org.email))?,
    );
    let subject = format!("{answer}: {summary}");
    let built = crate::smtp::build_calendar(&account, &to, &subject, &text, body, "REPLY")?;
    match crate::smtp::send(&account.smtp, &auth, &built).await {
        Ok(()) => {
            crate::commands::after_sent(app, state, &account, built.raw, None).await;
            Ok(())
        }
        Err(f) if f.retry => {
            let q = crate::db::Queued {
                account_id: account.id.clone(),
                subject: subject.clone(),
                to_text: org.email.clone(),
                env_from: built.from,
                env_to: built.rcpts,
                raw: built.raw,
                replied_src: None,
            };
            state.db.outbox_add(&q, &format!("{:#}", f.error))?;
            crate::outbox::changed(app, Some(&subject), None);
            Ok(())
        }
        Err(f) => Err(f.error),
    }
}

// ---- CalDAV ---------------------------------------------------------------------------------

fn secret_key(id: &str) -> String {
    format!("caldav:{id}")
}

#[tauri::command]
pub async fn caldav_discover(
    state: State<'_, AppState>,
    url: String,
    user: String,
    password: String,
    account: Option<String>,
) -> CmdResult<Vec<Found>> {
    if let Some(login) = dav::google_login(&state, account.as_deref()) {
        let dav = dav::connect(&state, account.as_deref(), &login, "").map_err(err)?;
        return dav::discover_google(&dav, &login, Kind::Cal)
            .await
            .map_err(|e| format!("{e:#}"));
    }
    let pass = match (&account, password.is_empty()) {
        (Some(a), true) => state.store.password(a).map_err(err)?,
        _ => password,
    };
    let url = match url.trim() {
        "" => dav::guess(&user, Kind::Cal)
            .or_else(|| user.rsplit_once('@').map(|(_, d)| format!("https://{d}/")))
            .ok_or("no-url")?,
        u => u.to_string(),
    };
    dav::discover(&Dav::new(user.trim(), &pass), &url, Kind::Cal)
        .await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub fn caldav_add(
    app: AppHandle,
    state: State<'_, AppState>,
    calendar: CalendarInfo,
    password: String,
) -> CmdResult<CalendarInfo> {
    let mut c = calendar;
    c.id = uuid::Uuid::new_v4().to_string();
    c.url = c.url.trim().to_string();
    c.synced = None;
    c.error = None;
    if c.url.is_empty() {
        return Err("no-url".into());
    }
    let p = path(&state);
    let known = |f: &CalFile| {
        f.calendars
            .iter()
            .any(|x| x.url == c.url && x.user == c.user)
    };
    if state.calendars.read(&p, known) {
        return Err("already-added".into());
    }
    if c.color.is_empty() {
        let n = state.calendars.read(&p, |f| f.calendars.len());
        c.color = COLORS[(n + 1) % COLORS.len()].into();
    }
    if c.account.is_none() {
        state
            .store
            .set_secret(&secret_key(&c.id), &password)
            .map_err(err)?;
    }
    let added = state
        .calendars
        .change(&p, |f| {
            if known(f) {
                return Err("already-added".to_string());
            }
            f.calendars.push(c.clone());
            Ok(c.clone())
        })
        .map_err(err)?;
    let added = match added {
        Ok(a) => a,
        Err(e) => {
            let _ = state.store.set_secret(&secret_key(&c.id), "");
            return Err(e);
        }
    };
    changed(&app);
    spawn_sync(&app, Some(added.id.clone()));
    Ok(added)
}

/// Stop syncing a calendar: its events leave this computer (they stay on the server).
#[tauri::command]
pub fn caldav_remove(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if id == LOCAL {
        return Err("the local calendar stays".into());
    }
    state
        .calendars
        .change(&path(&state), |f| {
            f.calendars.retain(|c| c.id != id);
            f.events.retain(|e| e.cal != id);
            f.gone.retain(|g| g.cal != id);
        })
        .map_err(err)?;
    let _ = state.store.set_secret(&secret_key(&id), "");
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn calendar_sync(app: AppHandle, id: Option<String>) -> CmdResult<Vec<CalendarInfo>> {
    sync(&app, id.as_deref()).await;
    let st = app.state::<AppState>();
    Ok(st
        .calendars
        .read(&path(&st), |f| with_local(f.calendars.clone())))
}

fn spawn_sync(app: &AppHandle, id: Option<String>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { sync(&app, id.as_deref()).await });
}

/// Sync at start and every so often; reminders every half minute.
pub fn start(app: &AppHandle) {
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(25)).await;
        loop {
            sync(&a, None).await;
            tokio::time::sleep(EVERY).await;
        }
    });
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        // Reminders that came due while Vistivka was closed are not shown late.
        let mut last = now();
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let t = now();
            remind(&a, last, t);
            last = t;
        }
    });
}

/// Show the reminders that came due in (since, until].
fn remind(app: &AppHandle, since: i64, until: i64) {
    let st = app.state::<AppState>();
    let p = path(&st);
    // Occurrences starting up to a week ahead can have a reminder due now.
    let due = due(
        st.calendars
            .range(&p, since - 60_000, until + 7 * 86_400_000, false),
        since,
        until,
    );
    let lang = st.lang.read().unwrap().clone();
    for (o, m) in due {
        let key = format!("{}|{}|{m}", o.id, o.start);
        if !st.calendars.fired.lock().unwrap().insert(key) {
            continue;
        }
        let when = chrono::DateTime::from_timestamp_millis(o.start)
            .map(|d| d.with_timezone(&chrono::Local))
            .map(|d| {
                if o.all_day {
                    d.format("%d.%m").to_string()
                } else {
                    d.format("%H:%M").to_string()
                }
            })
            .unwrap_or_default();
        let title = if o.summary.is_empty() {
            crate::i18n::t(&lang, "calNoTitle").to_string()
        } else {
            o.summary.clone()
        };
        let body = if o.location.is_empty() {
            when
        } else {
            format!("{when} · {}", o.location)
        };
        crate::notify::show(app, &title, &body);
    }
}

/// The reminders that come due in (since, until]: an occurrence with how many
/// minutes before it the reminder is.
fn due(occ: Vec<Occurrence>, since: i64, until: i64) -> Vec<(Occurrence, i64)> {
    occ.into_iter()
        .flat_map(|o| o.alarms.clone().into_iter().map(move |m| (o.clone(), m)))
        .filter(|(o, m)| {
            let at = o.start - m * 60_000;
            at > since && at <= until
        })
        .collect()
}

async fn sync(app: &AppHandle, id: Option<&str>) {
    let st = app.state::<AppState>();
    let p = path(&st);
    let ids: Vec<String> = st.calendars.read(&p, |f| {
        f.calendars
            .iter()
            .filter(|c| c.id != LOCAL && !c.url.is_empty())
            .filter(|c| id.is_none_or(|id| c.id == id))
            .map(|c| c.id.clone())
            .collect()
    });
    for id in ids {
        if let Err(e) = sync_one(app, &id).await {
            log::warn!("calendar sync: {e:#}");
        }
    }
}

async fn sync_one(app: &AppHandle, id: &str) -> Result<()> {
    let st = app.state::<AppState>();
    let _one = st.calendars.syncing.lock().await;
    let p = path(&st);
    let Some(cal) = st
        .calendars
        .read(&p, |f| f.calendars.iter().find(|c| c.id == id).cloned())
    else {
        return Ok(());
    };
    let result = match dav::connect(&st, cal.account.as_deref(), &cal.user, &secret_key(&cal.id)) {
        Ok(dav) => run_sync(&st, &p, &cal, &dav).await,
        Err(e) => Err(e),
    };
    let denied = matches!(&result, Ok(true));
    st.calendars.change(&p, |f| {
        if let Some(c) = f.calendars.iter_mut().find(|c| c.id == id) {
            c.synced = Some(now());
            c.error = result.as_ref().err().map(|e| format!("{e:#}"));
            c.read_only |= denied;
        }
    })?;
    changed(app);
    result.map(|_| ())
}

/// One round, as for contacts: deletions and changes go up, then what changed
/// on the server comes down; the server's copy wins a conflict.
async fn run_sync(st: &AppState, path: &Path, cal: &CalendarInfo, dav: &Dav) -> Result<bool> {
    let c = &st.calendars;
    let mut denied = false;
    let gone: Vec<Gone> = c.read(path, |f| {
        f.gone.iter().filter(|g| g.cal == cal.id).cloned().collect()
    });
    for g in gone {
        dav::delete(dav, &dav::join(&cal.url, &g.href), &g.etag).await?;
        c.change(path, |f| {
            f.gone.retain(|x| !(x.cal == g.cal && x.href == g.href))
        })?;
    }
    let dirty: Vec<CalEvent> = c.read(path, |f| {
        f.events
            .iter()
            .filter(|e| e.cal == cal.id && e.dirty)
            .cloned()
            .collect()
    });
    for e in dirty {
        let text = ics::write(&e);
        let new = e.href.is_empty();
        let url = if new {
            dav::new_item_url(&cal.url, &e.uid, "ics")
        } else {
            dav::join(&cal.url, &e.href)
        };
        let href = if new {
            dav::path_of(&url)
        } else {
            e.href.clone()
        };
        let res = dav::put(
            dav,
            &url,
            &text,
            if new { None } else { Some(&e.etag) },
            Kind::Cal,
        )
        .await?;
        denied |= matches!(res, Put::Denied);
        c.change(path, |f| {
            let Some(x) = f.events.iter_mut().find(|x| x.id == e.id) else {
                return;
            };
            match &res {
                Put::Done(etag) => {
                    x.href = href.clone();
                    x.etag = etag.clone();
                    x.ics = text.clone();
                    if x.updated == e.updated {
                        x.dirty = false;
                    }
                }
                Put::Conflict => {
                    x.href = href.clone();
                    x.etag.clear();
                    x.dirty = false;
                }
                Put::Denied => {
                    x.etag.clear();
                    x.dirty = false;
                }
            }
        })?;
        if new && matches!(res, Put::Denied) {
            c.change(path, |f| f.events.retain(|x| x.id != e.id))?;
        }
    }
    let since = (chrono::Utc::now() - chrono::Duration::days(PAST_DAYS))
        .format("%Y%m%dT000000Z")
        .to_string();
    let remote = dav::list(dav, &cal.url, Kind::Cal, Some(&since)).await?;
    let local: Vec<(String, String, bool)> = c.read(path, |f| {
        f.events
            .iter()
            .filter(|e| e.cal == cal.id && !e.href.is_empty())
            .map(|e| (e.href.clone(), e.etag.clone(), e.dirty))
            .collect()
    });
    let (fetch, dropped) = dav::plan(&local, &remote);
    let items = if fetch.is_empty() {
        vec![]
    } else {
        dav::fetch(dav, &cal.url, Kind::Cal, &fetch).await?
    };
    let t = now();
    c.change(path, |f| {
        let dropped: Vec<String> = dropped.iter().map(|h| dav::path_of(h)).collect();
        f.events.retain(|e| {
            !(e.cal == cal.id
                && !e.dirty
                && !e.href.is_empty()
                && dropped.contains(&dav::path_of(&e.href)))
        });
        for (href, etag, text) in items {
            let Some(mut e) = ics::events(&text).into_iter().next() else {
                continue;
            };
            e.cal = cal.id.clone();
            e.href = href.clone();
            e.etag = etag;
            e.dirty = false;
            e.updated = t;
            let key = dav::path_of(&href);
            match f
                .events
                .iter_mut()
                .find(|x| x.cal == cal.id && !x.href.is_empty() && dav::path_of(&x.href) == key)
            {
                Some(x) if x.dirty => {}
                Some(x) => {
                    e.id = x.id.clone();
                    *x = e;
                }
                None => {
                    e.id = uuid::Uuid::new_v4().to_string();
                    f.events.push(e);
                }
            }
        }
    })?;
    Ok(denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminders_come_due_once_in_their_window() {
        let o = |start: i64, alarms: Vec<i64>| Occurrence {
            id: "e".into(),
            of: String::new(),
            cal: LOCAL.into(),
            summary: "x".into(),
            location: String::new(),
            all_day: false,
            start,
            end: start + 3_600_000,
            repeats: false,
            alarms,
        };
        let start = 10 * 3_600_000;
        let list = || vec![o(start, vec![0, 15, 1440])];
        // 15 minutes before: due in the half minute that holds that moment, not in the one before.
        let at15 = start - 15 * 60_000;
        let hit = due(list(), at15 - 30_000, at15);
        assert_eq!(hit.iter().map(|(_, m)| *m).collect::<Vec<_>>(), vec![15]);
        assert!(due(list(), at15 - 60_000, at15 - 30_000).is_empty());
        // At the start, and a day before.
        assert_eq!(due(list(), start - 1, start).len(), 1);
        assert_eq!(
            due(list(), start - 86_400_000 - 1, start - 86_400_000)[0].1,
            1440
        );
        // Long gone (Vistivka was closed): not shown late.
        assert!(due(list(), start + 3_600_000, start + 3_630_000).is_empty());
    }

    #[test]
    fn range_hides_hidden_calendars_and_cancelled() {
        let dir = std::env::temp_dir().join(format!("vistivka-cal-{}", uuid::Uuid::new_v4()));
        let file = dir.join(FILE);
        let c = Calendars::default();
        c.change(&file, |f| {
            f.calendars.push(CalendarInfo {
                id: "work".into(),
                hidden: true,
                ..Default::default()
            });
            for (id, cal, status) in [
                ("a", LOCAL, ""),
                ("b", "work", ""),
                ("c", LOCAL, "cancelled"),
            ] {
                f.events.push(CalEvent {
                    id: id.into(),
                    cal: cal.into(),
                    start: "2026-12-11T10:00:00Z".into(),
                    end: "2026-12-11T11:00:00Z".into(),
                    status: status.into(),
                    ..Default::default()
                });
            }
        })
        .unwrap();
        let from = chrono::DateTime::parse_from_rfc3339("2026-12-11T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let r = c.range(&file, from, from + 86_400_000, false);
        assert_eq!(
            r.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["a"]
        );
        assert_eq!(c.range(&file, from, from + 86_400_000, true).len(), 2);
        assert!(
            c.read(&file, |f| f.calendars.iter().any(|x| x.id == LOCAL)),
            "the local calendar is added"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
