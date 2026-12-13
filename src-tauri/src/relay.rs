//! News of new mail: the system notification, and beyond it Telegram,
//! Discord, Slack, ntfy, Pushover, Gotify or any webhook. Each channel covers
//! chosen mailboxes and folders and fills its own text template. An AI
//! connection (Claude's Messages API or an OpenAI-style one) may be asked
//! about each message; its answer goes into the text as {ai}.
//!
//! Tokens and webhook addresses are secrets kept like account passwords:
//! "channel:<id>" and "ai:<id>".

use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};

use crate::db::NewMessage;
use crate::models::{covers, Account, AiConnection, Channel, Settings};
use crate::{i18n, mailparse, net, AppState};

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

const SEND_TIMEOUT: Duration = Duration::from_secs(20);
const AI_TIMEOUT: Duration = Duration::from_secs(120);
/// More new messages than this at once go out as one summary.
const DIGEST_OVER: usize = 5;
/// Lines listed in a summary.
const DIGEST_LINES: usize = 10;
/// At most this many messages of one batch are given to an AI.
const AI_PER_BATCH: usize = 5;
/// Characters of a message's text given to an AI.
const AI_TEXT_MAX: usize = 12_000;
/// Claude model used when the connection names none.
const CLAUDE_DEFAULT: &str = "claude-opus-5-5";

pub fn channel_key(id: &str) -> String {
    format!("channel:{id}")
}

pub fn ai_key(id: &str) -> String {
    format!("ai:{id}")
}

/// One new message as a notification shows it.
#[derive(Clone)]
struct Item {
    account: String,
    email: String,
    folder: String,
    from: String,
    from_address: String,
    subject: String,
    preview: String,
    /// Unix milliseconds.
    date: i64,
    account_id: String,
    path: String,
    uid: u32,
}

// ---- status shown in the settings --------------------------------------------

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Unix seconds of the last success.
    last_ok: Option<i64>,
    last_error: Option<String>,
    error_at: Option<i64>,
}

fn statuses() -> &'static Mutex<HashMap<String, Status>> {
    static S: OnceLock<Mutex<HashMap<String, Status>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub(crate) fn record(id: &str, result: &Result<()>) {
    let now = chrono::Utc::now().timestamp();
    let mut map = statuses().lock().unwrap();
    let s = map.entry(id.to_string()).or_default();
    match result {
        Ok(()) => {
            s.last_ok = Some(now);
            s.last_error = None;
        }
        Err(e) => {
            log::warn!("relay {id}: {e:#}");
            s.last_error = Some(format!("{e:#}"));
            s.error_at = Some(now);
        }
    }
}

// ---- text ----------------------------------------------------------------------

/// The text a channel sends unless its own template says otherwise.
pub const DEFAULT_TEMPLATE: &str = "✉ {from}: {subject}\n{preview}\n\n{ai}\n{account} · {folder}";

fn template_of(ch: &Channel) -> String {
    if ch.template.trim().is_empty() {
        DEFAULT_TEMPLATE.to_string()
    } else {
        ch.template.clone()
    }
}

/// Unix milliseconds as local "dd.mm.yyyy hh:mm".
fn local_date(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}

/// The template with its {placeholders} filled in one pass (text from the
/// message is never read as a placeholder itself).
fn fill(template: &str, it: &Item, ai: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\{([A-Za-z]+)\}").unwrap());
    let out = re.replace_all(template, |c: &regex::Captures| match &c[1] {
        "from" => it.from.clone(),
        "fromAddress" => it.from_address.clone(),
        "subject" => it.subject.clone(),
        "preview" => it.preview.clone(),
        "account" => it.account.clone(),
        "email" => it.email.clone(),
        "folder" => it.folder.clone(),
        "date" => local_date(it.date),
        "ai" => ai.to_string(),
        _ => c[0].to_string(),
    });
    tidy(&out)
}

/// No blank lines left by empty placeholders at the ends or doubled inside.
fn tidy(s: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in s.lines().map(str::trim_end) {
        if line.trim().is_empty() && out.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// First line: the title where the service has one; the rest: the message.
fn title_body(text: &str) -> (String, String) {
    let (title, rest) = text.split_once('\n').unwrap_or((text, ""));
    let rest = rest.trim();
    (
        title.trim().to_string(),
        if rest.is_empty() {
            title.trim().to_string()
        } else {
            rest.to_string()
        },
    )
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

fn digest(items: &[Item], lang: &str) -> String {
    let first = &items[0];
    let mut out = i18n::t(lang, "relayDigest")
        .replace("{n}", &items.len().to_string())
        .replace("{account}", &first.account)
        .replace("{folder}", &first.folder);
    for it in items.iter().take(DIGEST_LINES) {
        out.push_str(&format!("\n• {}: {}", it.from, it.subject));
    }
    if items.len() > DIGEST_LINES {
        out.push('\n');
        out.push_str(
            &i18n::t(lang, "relayMore").replace("{n}", &(items.len() - DIGEST_LINES).to_string()),
        );
    }
    out
}

// ---- sending ---------------------------------------------------------------------

fn server(ch: &Channel, default: &str) -> Result<String> {
    let s = ch.server.trim().trim_end_matches('/');
    let s = if s.is_empty() { default } else { s };
    if s.is_empty() {
        bail!("server address is not set");
    }
    Ok(s.to_string())
}

fn need(value: &str, what: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{what} is not set");
    }
    Ok(())
}

/// Send one text through a channel. `item`: the message, for webhooks.
async fn deliver(
    ch: &Channel,
    secret: &str,
    text: &str,
    item: Option<&Item>,
    ai: &str,
) -> Result<()> {
    let (title, body) = title_body(text);
    let secret = secret.trim();
    let (status, resp) = match ch.kind.as_str() {
        "telegram" => {
            need(secret, "bot token")?;
            need(&ch.target, "chat id")?;
            let url = format!("https://api.telegram.org/bot{secret}/sendMessage");
            let msg = json!({ "chat_id": ch.target.trim(), "text": cut(text, 4096), "disable_web_page_preview": true });
            net::post_json(&url, &[], &msg, SEND_TIMEOUT).await?
        }
        "discord" => {
            need(secret, "webhook address")?;
            net::post_json(
                secret,
                &[],
                &json!({ "content": cut(text, 2000), "username": "Vistivka" }),
                SEND_TIMEOUT,
            )
            .await?
        }
        "slack" => {
            need(secret, "webhook address")?;
            net::post_json(
                secret,
                &[],
                &json!({ "text": cut(text, 3900) }),
                SEND_TIMEOUT,
            )
            .await?
        }
        "ntfy" => {
            need(&ch.topic, "topic")?;
            let url = server(ch, "https://ntfy.sh")?;
            let bearer = format!("Bearer {secret}");
            let headers: Vec<(&str, &str)> = if secret.is_empty() {
                vec![]
            } else {
                vec![("Authorization", bearer.as_str())]
            };
            let msg = json!({ "topic": ch.topic.trim(), "title": cut(&title, 250), "message": cut(&body, 4000) });
            net::post_json(&url, &headers, &msg, SEND_TIMEOUT).await?
        }
        "pushover" => {
            need(secret, "application token")?;
            need(&ch.target, "user key")?;
            let msg = json!({ "token": secret, "user": ch.target.trim(), "title": cut(&title, 250), "message": cut(&body, 1024) });
            net::post_json(
                "https://api.pushover.net/1/messages.json",
                &[],
                &msg,
                SEND_TIMEOUT,
            )
            .await?
        }
        "gotify" => {
            need(secret, "application token")?;
            let url = format!("{}/message", server(ch, "")?);
            let msg = json!({ "title": title, "message": body, "priority": 5 });
            net::post_json(&url, &[("X-Gotify-Key", secret)], &msg, SEND_TIMEOUT).await?
        }
        "webhook" => {
            need(secret, "webhook address")?;
            let mut msg = json!({ "event": "new_mail", "text": text, "title": title });
            if let Some(it) = item {
                msg["account"] = json!(it.account);
                msg["email"] = json!(it.email);
                msg["folder"] = json!(it.folder);
                msg["from"] = json!(it.from);
                msg["fromAddress"] = json!(it.from_address);
                msg["subject"] = json!(it.subject);
                msg["preview"] = json!(it.preview);
                msg["date"] =
                    json!(chrono::DateTime::from_timestamp_millis(it.date).map(|d| d.to_rfc3339()));
                msg["ai"] = json!(ai);
            }
            net::post_json(secret, &[], &msg, SEND_TIMEOUT).await?
        }
        k => bail!("unknown channel type {k}"),
    };
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(anyhow!("HTTP {status}: {}", answer_error(&resp)))
    }
}

/// The readable part of an error answer.
fn answer_error(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let text = [
        &v["description"],
        &v["error"]["message"],
        &v["error"],
        &v["message"],
        &v["errors"][0],
    ]
    .into_iter()
    .find_map(|x| x.as_str().map(str::to_string))
    .unwrap_or_else(|| body.trim().to_string());
    cut(&text, 300)
}

// ---- AI ------------------------------------------------------------------------------

/// Ask an AI service: `system` says what to do, `user` is the material.
pub async fn ask(conn: &AiConnection, key: &str, system: &str, user: &str) -> Result<String> {
    let base = conn.url.trim().trim_end_matches('/');
    need(base, "address")?;
    let key = key.trim();
    let model = conn.model.trim();
    let (status, resp) = if conn.api == "anthropic" {
        need(key, "API key")?;
        let url = if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        };
        let model = if model.is_empty() {
            CLAUDE_DEFAULT
        } else {
            model
        };
        let mut body = json!({
            "model": model,
            "max_tokens": 16000,
            "messages": [{ "role": "user", "content": user }],
        });
        if !system.trim().is_empty() {
            body["system"] = json!(system);
        }
        let mut headers = vec![("x-api-key", key), ("anthropic-version", "2026-10-21")];
        // If the model declines, Anthropic's own server retries on a fallback
        // model it picks (proxies and other hosts may not know the field).
        let official = net::parse_url(&url).is_ok_and(|u| u.host == "api.anthropic.com");
        if official
            && ["claude-opus-5", "claude-fable-5", "claude-sonnet-5-5"]
                .iter()
                .any(|p| model.starts_with(p))
        {
            body["fallbacks"] = json!("default");
            headers.push(("anthropic-beta", "server-side-fallback-2026-07-01"));
        }
        net::post_json(&url, &headers, &body, AI_TIMEOUT).await?
    } else {
        need(model, "model")?;
        let url = format!("{base}/chat/completions");
        let mut messages = Vec::new();
        if !system.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": system }));
        }
        messages.push(json!({ "role": "user", "content": user }));
        let bearer = format!("Bearer {key}");
        let headers: Vec<(&str, &str)> = if key.is_empty() {
            vec![]
        } else {
            vec![("Authorization", bearer.as_str())]
        };
        net::post_json(
            &url,
            &headers,
            &json!({ "model": model, "messages": messages }),
            AI_TIMEOUT,
        )
        .await?
    };
    if !(200..300).contains(&status) {
        bail!("HTTP {status}: {}", answer_error(&resp));
    }
    let v: Value = serde_json::from_str(&resp)
        .map_err(|_| anyhow!("not a JSON answer: {}", cut(&resp, 200)))?;
    let text = if conn.api == "anthropic" {
        if v["stop_reason"] == "refusal" {
            bail!("the model declined to answer");
        }
        v["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default()
    } else {
        v["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        bail!("the answer has no text");
    }
    Ok(text)
}

/// What an AI is given about a message.
fn material(it: &Item, text: &str) -> String {
    format!(
        "From: {} <{}>\nSubject: {}\nDate: {}\nMailbox: {} ({}), folder {}\n\n{}",
        it.from,
        it.from_address,
        it.subject,
        local_date(it.date),
        it.account,
        it.email,
        it.folder,
        text.chars().take(AI_TEXT_MAX).collect::<String>()
    )
}

/// The message's text, downloaded without marking it read.
async fn message_text(app: &AppHandle, it: &Item) -> String {
    let st = app.state::<AppState>();
    let Ok(raw) = crate::commands::fetch_raw(&st, &it.account_id, &it.path, it.uid).await else {
        return it.preview.clone();
    };
    match mailparse::parse_full(&raw) {
        Ok(m) => match (m.body.text, m.body.html) {
            (Some(t), _) if !t.trim().is_empty() => t,
            (_, Some(h)) => mailparse::html_to_text(&h),
            _ => it.preview.clone(),
        },
        Err(_) => it.preview.clone(),
    }
}

/// Answers of one batch, so channels sharing an AI connection ask once.
#[derive(Default)]
struct Answers {
    by: HashMap<(String, u32), String>,
    asked: usize,
}

async fn ai_answer(
    app: &AppHandle,
    settings: &Settings,
    ch: &Channel,
    it: &Item,
    answers: &mut Answers,
) -> String {
    if ch.ai.is_empty() || settings.ai.is_empty() {
        return String::new();
    }
    // Mail outside what the AI may read never goes to it.
    if !covers(&settings.ai_scope, &it.account_id, &it.path) {
        return String::new();
    }
    let prompt = prompt_of(ch, &app.state::<AppState>().lang());
    let k = (format!("{}\n{prompt}", ch.ai), it.uid);
    if let Some(a) = answers.by.get(&k) {
        return a.clone();
    }
    if answers.asked >= AI_PER_BATCH {
        return String::new();
    }
    answers.asked += 1;
    let st = app.state::<AppState>();
    let text = message_text(app, it).await;
    let answer = ask_in_turn(&st, &chain(settings, &ch.ai), &prompt, &material(it, &text))
        .await
        .unwrap_or_default();
    answers.by.insert(k, answer.clone());
    answer
}

/// The channel's instruction for {ai}, or a short summary in the user's language.
fn prompt_of(ch: &Channel, lang: &str) -> String {
    if ch.ai_prompt.trim().is_empty() {
        i18n::t(lang, "aiPromptDefault").to_string()
    } else {
        ch.ai_prompt.clone()
    }
}

/// The connections to try, in turn: `first` (an id) if there is such a one,
/// then the rest in the user's order.
pub fn chain(settings: &Settings, first: &str) -> Vec<AiConnection> {
    let mut list = settings.ai.clone();
    if let Some(i) = list.iter().position(|a| a.id == first) {
        let it = list.remove(i);
        list.insert(0, it);
    }
    list
}

/// Ask the connections in turn until one answers: one that fails (no
/// connection, a wrong key, a limit, trouble at the service) passes the
/// question on to the next. When all fail, each one's error is told.
pub async fn ask_in_turn(
    st: &AppState,
    conns: &[AiConnection],
    system: &str,
    user: &str,
) -> Result<String> {
    Ok(ask_in_turn_by(st, conns, system, user).await?.0)
}

/// `ask_in_turn`, with the name of the connection that answered.
pub async fn ask_in_turn_by(
    st: &AppState,
    conns: &[AiConnection],
    system: &str,
    user: &str,
) -> Result<(String, String)> {
    let key = |id: &str| st.store.secret(&ai_key(id)).unwrap_or_default();
    try_in_turn(conns, key, system, user).await
}

async fn try_in_turn(
    conns: &[AiConnection],
    key: impl Fn(&str) -> String,
    system: &str,
    user: &str,
) -> Result<(String, String)> {
    let mut errors = Vec::new();
    for conn in conns {
        match ask(conn, &key(&conn.id), system, user).await {
            Ok(text) => {
                record(&conn.id, &Ok(()));
                return Ok((text, conn.name.clone()));
            }
            Err(e) => {
                errors.push((conn.name.clone(), format!("{e:#}")));
                record(&conn.id, &Err(e));
            }
        }
    }
    match errors.len() {
        0 => bail!("ai:none"),
        1 => bail!("{}", errors.remove(0).1),
        _ => bail!(
            "{}",
            errors
                .iter()
                .map(|(name, e)| format!("{name}: {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

// ---- new mail ----------------------------------------------------------------------

/// Display name of a folder: special folders by their role, in the UI language.
fn folder_title(app: &AppHandle, account_id: &str, path: &str, lang: &str) -> String {
    let st = app.state::<AppState>();
    let f = st.db.folders().ok().and_then(|fs| {
        fs.into_iter()
            .find(|f| f.account_id == account_id && f.path == path)
    });
    match f {
        Some(f) => match f.role.as_deref() {
            Some(role) => {
                let t = i18n::t(lang, &format!("folder:{role}"));
                if t.is_empty() {
                    f.name
                } else {
                    t.to_string()
                }
            }
            None => f.name,
        },
        None => path.to_string(),
    }
}

/// Folders of an account that notifications watch (the inbox and the open
/// folder are synced anyway).
pub fn watched(settings: &Settings, account_id: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut add = |scope: &crate::models::Scope| {
        if let Some(f) = scope.get(account_id) {
            out.extend(f.iter().cloned());
        }
    };
    if settings.notifications {
        if let Some(s) = &settings.desktop_scope {
            add(s);
        }
    }
    for c in settings.channels.iter().filter(|c| c.enabled) {
        add(&c.scope);
    }
    out
}

fn desktop(app: &AppHandle, acc: &Account, fresh: &[&NewMessage], lang: &str) {
    if fresh.len() <= 3 {
        for m in fresh {
            let from = if m.from.name.is_empty() {
                &m.from.address
            } else {
                &m.from.name
            };
            let subject = if m.subject.is_empty() {
                i18n::t(lang, "noSubject").to_string()
            } else {
                m.subject.clone()
            };
            crate::notify::show(app, from, &subject);
        }
    } else {
        let body = i18n::t(lang, "newMessages").replace("{n}", &fresh.len().to_string());
        crate::notify::show(app, &acc.email, &body);
    }
}

/// New mail arrived in `folder`: tell whoever should know.
pub fn new_mail(app: &AppHandle, acc: &Account, folder: &str, fresh: &[NewMessage]) {
    let fresh: Vec<&NewMessage> = fresh.iter().filter(|m| !m.seen).collect();
    if fresh.is_empty() {
        return;
    }
    let st = app.state::<AppState>();
    let settings = st.store.settings();
    let lang = st.lang();
    if settings.notifications {
        let on = match &settings.desktop_scope {
            None => {
                st.db
                    .folder_by_role(&acc.id, "inbox")
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "INBOX".into())
                    == folder
            }
            Some(s) => covers(s, &acc.id, folder),
        };
        if on {
            desktop(app, acc, &fresh, &lang);
        }
    }
    let channels: Vec<Channel> = settings
        .channels
        .iter()
        .filter(|c| c.enabled && covers(&c.scope, &acc.id, folder))
        .cloned()
        .collect();
    if channels.is_empty() {
        return;
    }
    let folder_name = folder_title(app, &acc.id, folder, &lang);
    let no_subject = i18n::t(&lang, "noSubject");
    let items: Vec<Item> = fresh
        .iter()
        .map(|m| Item {
            account: acc.name.clone(),
            email: acc.email.clone(),
            folder: folder_name.clone(),
            from: if m.from.name.is_empty() {
                m.from.address.clone()
            } else {
                m.from.name.clone()
            },
            from_address: m.from.address.clone(),
            subject: if m.subject.is_empty() {
                no_subject.to_string()
            } else {
                m.subject.clone()
            },
            preview: m.preview.clone(),
            date: m.date,
            account_id: acc.id.clone(),
            path: folder.to_string(),
            uid: m.uid,
        })
        .collect();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut answers = Answers::default();
        for ch in channels {
            let result = send_batch(&app, &settings, &ch, &items, &lang, &mut answers).await;
            record(&ch.id, &result);
        }
    });
}

async fn send_batch(
    app: &AppHandle,
    settings: &Settings,
    ch: &Channel,
    items: &[Item],
    lang: &str,
    answers: &mut Answers,
) -> Result<()> {
    let st = app.state::<AppState>();
    let secret = st.store.secret(&channel_key(&ch.id)).unwrap_or_default();
    let template = template_of(ch);
    let wants_ai = template.contains("{ai}") || ch.kind == "webhook";
    // Webhooks are for programs: every message on its own.
    if ch.kind == "webhook" || items.len() <= DIGEST_OVER {
        for it in items {
            let ai = if wants_ai {
                ai_answer(app, settings, ch, it, answers).await
            } else {
                String::new()
            };
            deliver(ch, &secret, &fill(&template, it, &ai), Some(it), &ai).await?;
        }
        Ok(())
    } else {
        deliver(ch, &secret, &digest(items, lang), None, "").await
    }
}

/// Send a ready text (an AI's summary, a rule's news) to a channel.
pub async fn send_text(app: &AppHandle, channel_id: &str, text: &str) -> Result<()> {
    let st = app.state::<AppState>();
    let settings = st.store.settings();
    let ch = settings
        .channels
        .iter()
        .find(|c| c.id == channel_id && c.enabled)
        .ok_or_else(|| anyhow!("the channel is off or gone"))?;
    let secret = st.store.secret(&channel_key(&ch.id)).unwrap_or_default();
    let result = deliver(ch, &secret, text, None, "").await;
    record(&ch.id, &result);
    result
}

// ---- commands ------------------------------------------------------------------------

fn sample(lang: &str) -> Item {
    Item {
        account: i18n::t(lang, "sampleAccount").to_string(),
        email: "me@example.com".into(),
        folder: i18n::t(lang, "folder:inbox").to_string(),
        from: i18n::t(lang, "sampleFrom").to_string(),
        from_address: "olena@example.com".into(),
        subject: i18n::t(lang, "sampleSubject").to_string(),
        preview: i18n::t(lang, "samplePreview").to_string(),
        date: chrono::Utc::now().timestamp_millis(),
        account_id: String::new(),
        path: String::new(),
        uid: 0,
    }
}

fn check_key(key: &str) -> CmdResult<()> {
    if key.starts_with("channel:") || key.starts_with("ai:") {
        Ok(())
    } else {
        Err("not a channel or AI key".into())
    }
}

/// Store (or with an empty value remove) a channel's or AI connection's token.
#[tauri::command]
pub fn secret_set(state: State<'_, AppState>, key: String, value: String) -> CmdResult<()> {
    check_key(&key)?;
    state.store.set_secret(&key, value.trim()).map_err(err)
}

/// Which of these keys have a stored value.
#[tauri::command]
pub fn secrets_known(state: State<'_, AppState>, keys: Vec<String>) -> Vec<String> {
    keys.into_iter()
        .filter(|k| check_key(k).is_ok() && state.store.secret(k).is_ok_and(|v| !v.is_empty()))
        .collect()
}

/// The token typed in the form, or the stored one.
fn typed_or_stored(state: &AppState, typed: Option<String>, key: &str) -> String {
    typed
        .filter(|t| !t.trim().is_empty())
        .or_else(|| state.store.secret(key).ok())
        .unwrap_or_default()
}

/// Send a sample message through a channel as the form has it now.
#[tauri::command]
pub async fn channel_test(
    app: AppHandle,
    channel: Channel,
    secret: Option<String>,
    plain: Option<bool>,
) -> CmdResult<()> {
    let st = app.state::<AppState>();
    let lang = st.lang();
    let secret = typed_or_stored(&st, secret, &channel_key(&channel.id));
    // Only whether the address and token work: one short line, no sample letter, no AI.
    if plain == Some(true) {
        let result = deliver(&channel, &secret, i18n::t(&lang, "channelHello"), None, "").await;
        record(&channel.id, &result);
        return result.map_err(err);
    }
    let template = template_of(&channel);
    let it = sample(&lang);
    // The channel's own instruction on the sample letter: what {ai} will say.
    let settings = st.store.settings();
    let wants_ai = template.contains("{ai}") || channel.kind == "webhook";
    let ai = if channel.ai.is_empty() || !wants_ai {
        String::new()
    } else if settings.ai.is_empty() {
        i18n::t(&lang, "sampleAi").to_string()
    } else {
        let text = format!("{}\n\n{}", it.preview, i18n::t(&lang, "sampleBody"));
        let conns = chain(&settings, &channel.ai);
        ask_in_turn(
            &st,
            &conns,
            &prompt_of(&channel, &lang),
            &material(&it, &text),
        )
        .await
        .unwrap_or_else(|e| format!("⚠ {e:#}"))
    };
    let result = deliver(
        &channel,
        &secret,
        &fill(&template, &it, &ai),
        Some(&it),
        &ai,
    )
    .await;
    record(&channel.id, &result);
    result.map_err(err)
}

#[derive(Serialize)]
pub struct TelegramChat {
    id: String,
    title: String,
}

/// Chats that wrote to the bot lately (to fill in the chat id).
#[tauri::command]
pub async fn telegram_chats(
    app: AppHandle,
    channel_id: String,
    token: Option<String>,
) -> CmdResult<Vec<TelegramChat>> {
    let st = app.state::<AppState>();
    let token = typed_or_stored(&st, token, &channel_key(&channel_id));
    if token.trim().is_empty() {
        return Err("bot token is not set".into());
    }
    let url = format!("https://api.telegram.org/bot{}/getUpdates", token.trim());
    let (status, body) = net::http_request("GET", &url, &[], None, SEND_TIMEOUT)
        .await
        .map_err(err)?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", answer_error(&body)));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let mut out: Vec<TelegramChat> = Vec::new();
    for u in v["result"].as_array().into_iter().flatten() {
        for key in [
            "message",
            "channel_post",
            "my_chat_member",
            "edited_message",
        ] {
            let chat = &u[key]["chat"];
            let Some(id) = chat["id"].as_i64() else {
                continue;
            };
            let id = id.to_string();
            if out.iter().any(|c| c.id == id) {
                continue;
            }
            let title = chat["title"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let name = [chat["first_name"].as_str(), chat["last_name"].as_str()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if name.is_empty() {
                        chat["username"].as_str().unwrap_or("?").to_string()
                    } else {
                        name
                    }
                });
            out.push(TelegramChat { id, title });
        }
    }
    Ok(out)
}

/// Run the connection's prompt on a sample message, as the form has it now.
#[tauri::command]
pub async fn ai_test(
    app: AppHandle,
    conn: AiConnection,
    secret: Option<String>,
) -> CmdResult<String> {
    let st = app.state::<AppState>();
    let lang = st.lang();
    let key = typed_or_stored(&st, secret, &ai_key(&conn.id));
    // A greeting is enough to see the address, key and model work, and costs next to nothing.
    let result = ask(&conn, &key, "", i18n::t(&lang, "aiTestHello")).await;
    record(
        &conn.id,
        &result.as_ref().map(|_| ()).map_err(|e| anyhow!("{e:#}")),
    );
    result.map_err(err)
}

/// A model the service offers: its id, and the name people see if the service gives one.
#[derive(Serialize, Debug, PartialEq)]
pub struct AiModel {
    pub id: String,
    pub name: String,
}

/// Models whose ids say they are not for chat (OpenAI lists them all together).
fn chat_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    ![
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "transcribe",
        "gpt-image",
    ]
    .iter()
    .any(|x| id.contains(x))
}

/// The models list of an answer: Anthropic's (only those still open to new
/// users, newest first, as it sends them) or OpenAI-style (by name).
fn parse_models(anthropic: bool, body: &str) -> Result<Vec<AiModel>> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| anyhow!("not a JSON answer: {}", cut(body, 200)))?;
    // OpenAI and most others wrap the list in "data"; Ollama's own API uses "models".
    let list = v["data"]
        .as_array()
        .or_else(|| v["models"].as_array())
        .or_else(|| v.as_array())
        .ok_or_else(|| anyhow!("the answer has no list of models"))?;
    let mut out: Vec<AiModel> = list
        .iter()
        .filter(|m| !anthropic || m["lifecycle"].as_str().is_none_or(|l| l == "active"))
        .filter_map(|m| {
            let id = m["id"].as_str().or_else(|| m["name"].as_str())?.trim();
            (!id.is_empty() && chat_model(id)).then(|| AiModel {
                id: id.to_string(),
                name: m["display_name"]
                    .as_str()
                    .or_else(|| m["name"].as_str().filter(|_| anthropic))
                    .unwrap_or(id)
                    .to_string(),
            })
        })
        .collect();
    if !anthropic {
        out.sort_by_key(|m| m.id.to_lowercase());
    }
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

/// The models the service at the form's address offers to this key.
#[tauri::command]
pub async fn ai_models(
    app: AppHandle,
    conn: AiConnection,
    secret: Option<String>,
) -> CmdResult<Vec<AiModel>> {
    let st = app.state::<AppState>();
    let key = typed_or_stored(&st, secret, &ai_key(&conn.id));
    let key = key.trim();
    let run = async {
        let base = conn.url.trim().trim_end_matches('/');
        need(base, "address")?;
        let anthropic = conn.api == "anthropic";
        let (status, resp) = if anthropic {
            need(key, "API key")?;
            let url = if base.ends_with("/v1") {
                format!("{base}/models?limit=1000")
            } else {
                format!("{base}/v1/models?limit=1000")
            };
            let headers = [("x-api-key", key), ("anthropic-version", "2026-10-21")];
            net::http_request("GET", &url, &headers, None, SEND_TIMEOUT).await?
        } else {
            let bearer = format!("Bearer {key}");
            let headers: Vec<(&str, &str)> = if key.is_empty() {
                vec![]
            } else {
                vec![("Authorization", bearer.as_str())]
            };
            net::http_request(
                "GET",
                &format!("{base}/models"),
                &headers,
                None,
                SEND_TIMEOUT,
            )
            .await?
        };
        if !(200..300).contains(&status) {
            bail!("HTTP {status}: {}", answer_error(&resp));
        }
        parse_models(anthropic, &resp)
    };
    run.await.map_err(err)
}

/// Last success and error of each channel and AI connection this session.
#[tauri::command]
pub fn relay_status() -> HashMap<String, Status> {
    statuses().lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local stand-in for an OpenAI-style service: answers every request with `text`.
    fn stub_ai(text: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let mut buf = vec![0u8; 65536];
                let mut got = Vec::new();
                // Read the head and the body the length says.
                loop {
                    let n = conn.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                    let head = String::from_utf8_lossy(&got).to_string();
                    if let Some(end) = head.find("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if got.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let body =
                    json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] })
                        .to_string();
                let _ = write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    fn conn(id: &str, url: &str) -> AiConnection {
        AiConnection {
            id: id.into(),
            name: id.into(),
            api: "openai".into(),
            url: url.into(),
            model: "m".into(),
        }
    }

    #[test]
    fn connections_are_tried_in_turn() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Nothing listens on a port just let go of.
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port())
        };
        let live = stub_ai("hello from the spare");
        let list = [conn("a", &dead), conn("b", &live)];
        let got = rt.block_on(try_in_turn(&list, |_| String::new(), "", "hi"));
        assert_eq!(
            got.unwrap(),
            ("hello from the spare".to_string(), "b".to_string())
        );
        // All fail: each one's error is told, by name.
        let both = [conn("a", &dead), conn("c", "")];
        let err = rt
            .block_on(try_in_turn(&both, |_| String::new(), "", "hi"))
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("a: ") && err.contains("\nc: address is not set"),
            "{err}"
        );
        // None at all.
        let err = rt
            .block_on(try_in_turn(&[], |_| String::new(), "", "hi"))
            .unwrap_err();
        assert_eq!(err.to_string(), "ai:none");
    }

    #[test]
    fn chain_puts_the_picked_one_first() {
        let s = Settings {
            ai: vec![conn("a", ""), conn("b", ""), conn("c", "")],
            ..Default::default()
        };
        let ids = |first: &str| {
            chain(&s, first)
                .into_iter()
                .map(|c| c.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(""), ["a", "b", "c"]);
        assert_eq!(ids("*"), ["a", "b", "c"]);
        assert_eq!(ids("c"), ["c", "a", "b"]);
        assert_eq!(ids("gone"), ["a", "b", "c"]);
    }

    #[test]
    fn models_lists() {
        let anthropic = r#"{"data":[
            {"type":"model","id":"claude-opus-5-5","display_name":"Claude Opus 5.5","lifecycle":"active"},
            {"type":"model","id":"claude-old-1","display_name":"Claude Old","lifecycle":"deprecated"},
            {"type":"model","id":"claude-haiku-5-5","display_name":"Claude Haiku 5.5"}
        ],"has_more":false}"#;
        assert_eq!(
            parse_models(true, anthropic).unwrap(),
            vec![
                AiModel {
                    id: "claude-opus-5-5".into(),
                    name: "Claude Opus 5.5".into()
                },
                AiModel {
                    id: "claude-haiku-5-5".into(),
                    name: "Claude Haiku 5.5".into()
                },
            ]
        );
        let openai = r#"{"object":"list","data":[
            {"id":"gpt-z","object":"model"},{"id":"text-embedding-3-large"},{"id":"gpt-a"},
            {"id":"whisper-1"},{"id":"gpt-a"}
        ]}"#;
        let ids: Vec<String> = parse_models(false, openai)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["gpt-a", "gpt-z"]);
        // Ollama's own list, in case the address lacks /v1.
        let ollama = r#"{"models":[{"name":"llama3.2:latest","model":"llama3.2:latest"}]}"#;
        assert_eq!(
            parse_models(false, ollama).unwrap()[0].id,
            "llama3.2:latest"
        );
        assert!(parse_models(false, "<html>").is_err());
        assert!(parse_models(false, r#"{"error":"x"}"#).is_err());
    }

    fn item() -> Item {
        Item {
            account: "Work".into(),
            email: "me@x.test".into(),
            folder: "Inbox".into(),
            from: "Olena".into(),
            from_address: "o@x.test".into(),
            subject: "Hi {ai} {preview}".into(),
            preview: "Text".into(),
            date: 0,
            account_id: "a".into(),
            path: "INBOX".into(),
            uid: 1,
        }
    }

    #[test]
    fn template_is_filled_once() {
        let t = "✉ {from} <{fromAddress}>\n{subject}\n\n\n{ai}\n{preview}\n{unknown}\n";
        let out = fill(t, &item(), "");
        // The subject's own braces stay as they are; empty {ai} leaves no hole.
        assert_eq!(
            out,
            "✉ Olena <o@x.test>\nHi {ai} {preview}\n\nText\n{unknown}"
        );
        assert_eq!(fill("{ai}", &item(), "short"), "short");
    }

    #[test]
    fn title_and_body() {
        assert_eq!(title_body("A\nB\nC"), ("A".into(), "B\nC".into()));
        assert_eq!(title_body("Only"), ("Only".into(), "Only".into()));
        assert_eq!(cut("abcdef", 4), "abc…");
    }

    #[test]
    fn digest_lists_and_counts() {
        let items: Vec<Item> = (0..12).map(|_| item()).collect();
        let d = digest(&items, "en");
        assert!(d.starts_with("12 new messages"), "{d}");
        assert_eq!(
            d.lines().filter(|l| l.starts_with('•')).count(),
            DIGEST_LINES
        );
        assert!(d.ends_with("… and 2 more"), "{d}");
    }

    #[test]
    fn watched_folders_come_from_enabled_rules() {
        let mut s = Settings::default();
        let mut scope = crate::models::Scope::new();
        scope.insert("a".into(), vec!["INBOX".into(), "Work".into()]);
        s.channels.push(Channel {
            id: "1".into(),
            enabled: true,
            scope: scope.clone(),
            ..Default::default()
        });
        let mut off = scope.clone();
        off.insert("a".into(), vec!["Off".into()]);
        s.channels.push(Channel {
            id: "2".into(),
            enabled: false,
            scope: off,
            ..Default::default()
        });
        assert_eq!(
            watched(&s, "a").into_iter().collect::<Vec<_>>(),
            ["INBOX", "Work"]
        );
        assert!(watched(&s, "b").is_empty());
    }
}
