//! Data types shared with the frontend (serialized as camelCase JSON).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    #[default]
    Ssl,
    Starttls,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub email: String,
    pub name: String,
    pub display_name: String,
    pub color: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    #[serde(default)]
    pub signature: String,
    #[serde(default = "yes")]
    pub save_sent: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub is_default: bool,
    /// OAuth 2.0 provider ("google") when the account signs in through the
    /// browser; `None` means a password. The keyring then holds the refresh token.
    #[serde(default)]
    pub oauth: Option<String>,
    /// Senders (lowercase addresses) whose remote images load without asking.
    #[serde(default)]
    pub trusted_senders: Vec<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub id: Option<String>,
    pub email: String,
    pub name: String,
    pub display_name: String,
    pub color: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    #[serde(default)]
    pub signature: String,
    pub save_sent: bool,
    pub enabled: bool,
    /// Empty string keeps the stored password.
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub oauth: Option<String>,
    /// A finished browser sign-in whose tokens this save should store.
    #[serde(default)]
    pub oauth_flow: Option<String>,
    /// `None` keeps the stored list.
    #[serde(default)]
    pub trusted_senders: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoConfig {
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    pub source: &'static str,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub account_id: String,
    pub path: String,
    pub name: String,
    pub role: Option<String>,
    pub selectable: bool,
    pub unseen: u32,
    pub total: u32,
    pub depth: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Addr {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSummary {
    pub id: i64,
    pub account_id: String,
    pub folder: String,
    pub uid: u32,
    pub subject: String,
    pub from: Addr,
    pub to: Vec<Addr>,
    pub date: i64,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub has_attachments: bool,
    pub preview: String,
    /// Ids of the user's labels on it.
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    pub index: usize,
    pub filename: String,
    pub content_type: String,
    pub size: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFull {
    #[serde(flatten)]
    pub summary: MessageSummary,
    pub cc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub message_id: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub has_remote_content: bool,
    /// It holds an invitation: the reader asks `invite_get`.
    pub invite: bool,
    /// OpenPGP: "encrypted", "signed", "key" or "" (see `pgp_open`).
    pub pgp: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum View {
    AllInbox,
    Unread,
    Flagged,
    /// Spam folders of every account.
    Junk,
    /// Local queue of messages waiting to be sent; not stored as messages.
    Outbox,
    Folder {
        account_id: String,
        path: String,
    },
    /// Messages with one of the user's labels, in every mailbox.
    Label {
        id: String,
    },
}

/// A message waiting in the local outbox.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxItem {
    pub id: i64,
    pub account_id: String,
    pub subject: String,
    /// Recipients as typed, for display.
    pub to: String,
    pub created: i64,
    pub attempts: u32,
    pub error: Option<String>,
    /// The server refused it for good: it waits for the user, not for a retry.
    pub failed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
    /// No connection: the message went to the outbox and will go out later.
    pub queued: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    pub view: View,
    #[serde(default)]
    pub search: String,
    pub limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "system" | "dark" | "light"
    pub theme: String,
    /// "auto" or a language code of src/i18n ("en", "uk", "de"…)
    pub language: String,
    pub sync_interval_min: u32,
    pub notifications: bool,
    pub load_remote_images: bool,
    pub initial_sync_count: u32,
    pub close_to_tray: bool,
    /// Minimizing the window hides it in the tray instead of the taskbar.
    pub minimize_to_tray: bool,
    pub show_info_panel: bool,
    pub dark_mail_body: bool,
    /// Windows: let WebView2 use the GPU. Off saves ~100 MB of RAM; applied on restart.
    pub hardware_acceleration: bool,
    /// OAuth client of type "Desktop app" from Google Cloud Console; empty means
    /// the one built in at compile time (VISTIVKA_GOOGLE_CLIENT_ID), if any.
    pub google_client_id: String,
    pub google_client_secret: String,
    /// Keep an IMAP IDLE connection per account so new mail arrives at once,
    /// not only on the next periodic check.
    pub push_mail: bool,
    /// Windows: the tray swallow flaps its wings while there is unread mail.
    pub tray_animation: bool,
    /// Senders whose new inbox mail goes straight to Spam, in every account:
    /// "name@example.com", or "@example.com" for a whole domain (subdomains too).
    pub blocked_senders: Vec<String>,
    /// Which mailboxes and folders the system notifications cover; none: every inbox.
    pub desktop_scope: Option<Scope>,
    /// Where else news of new mail goes: Telegram, Discord, ntfy…
    pub channels: Vec<Channel>,
    /// AI services new mail may be sent to (their answer can go into a notification).
    pub ai: Vec<AiConnection>,
    /// AI programs (Claude Desktop, Claude Code, Cursor…) reaching the mail
    /// through Vistivka over MCP. Off by default.
    pub mcp: McpSettings,
    /// Ready-made letters inserted from the compose window.
    pub templates: Vec<Template>,
    /// Download whole the messages of this many last days after each check,
    /// for reading offline and searching their text; 0: only when opened.
    pub offline_days: u32,
    /// The user's labels (coloured tags on messages).
    pub labels: Vec<Label>,
    /// Mailboxes and folders the AI connections may read on their own.
    pub ai_scope: Scope,
    /// New mail sorted by an AI's answer.
    pub ai_rules: Vec<AiRule>,
    /// Summaries of new mail written by an AI, each on its own schedule. When
    /// two are due at once they are made in this order.
    pub digests: Vec<Digest>,
    /// How often to look for a newer version: "daily" | "weekly" | "never".
    pub update_check: String,
    /// A newer version found: "ask" (installed on a click) | "auto" (downloaded
    /// and installed while the window is closed to the tray, or on quitting).
    pub update_install: String,
}

/// A coloured tag the user (or an AI rule) puts on messages.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color: String,
}

/// "Ask the AI <question> about each new message in <scope>; if it answers X, do Y."
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AiRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// AI connection asked; empty: the default one.
    pub ai: String,
    /// Folders whose new mail it looks at.
    pub scope: Scope,
    /// What the AI is asked about each message.
    pub question: String,
    pub outcomes: Vec<RuleOutcome>,
}

/// One answer of a rule and what follows from it.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleOutcome {
    /// The answer, e.g. "advertising"; "*": any other answer.
    pub answer: String,
    /// Label id to put on; empty: none.
    pub label: String,
    /// "" | "archive" | "junk" | "trash" | "name:<folder name>"
    pub folder: String,
    pub read: bool,
    pub flag: bool,
    /// A system notification.
    pub notify: bool,
    /// Also tell this channel (Telegram…); empty: none.
    pub channel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Digest {
    pub id: String,
    /// Empty: "Mail summary" in the interface's language.
    pub name: String,
    pub enabled: bool,
    /// Local time, "HH:MM": when it is made, or when its repeats start.
    pub time: String,
    /// Minutes between repeats from `time` until `until`; 0: once a day.
    pub every: u32,
    /// "HH:MM": the last repeat is at or before it.
    pub until: String,
    /// The days of the week it is made on: 1 = Monday … 7 = Sunday.
    pub days: Vec<u8>,
    /// AI connection; empty: the default one.
    pub ai: String,
    /// Folders summarized; empty: those the connection may read.
    pub scope: Scope,
    /// A system notification when it is ready.
    pub desktop: bool,
    /// Also sent to these channels.
    pub channels: Vec<String>,
    /// The user's own wishes, added to the request.
    pub prompt: String,
}

/// "HH:MM" in minutes from midnight.
fn minutes(hm: &str) -> Option<u32> {
    let (h, m) = hm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl Digest {
    /// When in the day it is made, in minutes from midnight: its time, then
    /// every so often until its end.
    pub fn slots(&self) -> Vec<u32> {
        let Some(start) = minutes(&self.time) else {
            return vec![];
        };
        let end = minutes(&self.until).unwrap_or(start);
        // Fewer than 5 minutes apart would only ask the AI about nothing.
        if self.every < 5 || end <= start {
            return vec![start];
        }
        (start..=end).step_by(self.every as usize).collect()
    }
}

impl Default for Digest {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: false,
            time: "08:00".into(),
            every: 0,
            until: "18:00".into(),
            days: (1..=7).collect(),
            ai: String::new(),
            scope: Scope::new(),
            desktop: true,
            channels: Vec::new(),
            prompt: String::new(),
        }
    }
}

/// A ready-made letter: {to}, {toFirst}, {me}, {date} are filled in on insertion.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Template {
    pub id: String,
    pub name: String,
    /// Used when the letter has no subject yet.
    pub subject: String,
    pub html: String,
}

/// The MCP server: on 127.0.0.1 only, guarded by a key (secret "mcp:token").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "McpSettingsRaw")]
pub struct McpSettings {
    pub enabled: bool,
    pub port: u16,
    /// The tools AI programs may use.
    pub tools: Vec<String>,
    /// Of the changing ones, those that wait for the user's OK in Vistivka.
    pub ask: Vec<String>,
    /// Mailboxes it may see; none: every one.
    pub accounts: Option<Vec<String>>,
    /// Only these folders (then `accounts` does not count); none: whole mailboxes.
    pub folders: Option<Scope>,
    /// Tool calls an hour, all programs together; 0: no limit.
    pub per_hour: u32,
    /// Messages sent an hour; 0: no limit.
    pub send_per_hour: u32,
    /// Where save_attachment puts files; empty: Downloads/Vistivka.
    pub save_dir: String,
    /// Programs may ask for access themselves (OAuth); the user confirms in Vistivka.
    pub oauth: bool,
    /// The tools there were when the user last saw the list: a newer reading tool
    /// is switched on for those who let AI programs read.
    pub seen: Vec<String>,
}

pub const MCP_READ: [&str; 8] = [
    "list_accounts",
    "list_folders",
    "search_messages",
    "get_message",
    "get_thread",
    "get_attachment",
    "list_labels",
    "search_contacts",
];
pub const MCP_ORGANIZE: [&str; 6] = [
    "mark_messages",
    "move_messages",
    "delete_messages",
    "label_messages",
    "create_draft",
    "save_attachment",
];
pub const MCP_SEND: [&str; 1] = ["send_message"];

pub fn mcp_all() -> Vec<String> {
    MCP_READ
        .iter()
        .chain(&MCP_ORGANIZE)
        .chain(&MCP_SEND)
        .map(|s| s.to_string())
        .collect()
}

impl Default for McpSettings {
    fn default() -> Self {
        McpSettingsRaw::default().into()
    }
}

/// As stored: a field left out takes its default.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct McpSettingsRaw {
    enabled: bool,
    port: Option<u16>,
    tools: Option<Vec<String>>,
    ask: Option<Vec<String>>,
    accounts: Option<Vec<String>>,
    folders: Option<Scope>,
    per_hour: Option<u32>,
    send_per_hour: Option<u32>,
    save_dir: Option<String>,
    oauth: Option<bool>,
    seen: Option<Vec<String>>,
}

impl From<McpSettingsRaw> for McpSettings {
    fn from(r: McpSettingsRaw) -> Self {
        let all = mcp_all();
        // At first: reading only.
        let mut tools = r
            .tools
            .unwrap_or_else(|| MCP_READ.iter().map(|s| s.to_string()).collect());
        // A reading tool a newer version brought is on where reading is; one the user turned off stays off.
        let seen = r.seen.unwrap_or_else(|| all.clone());
        if tools.iter().any(|t| t == "get_message") {
            for t in MCP_READ {
                if !seen.iter().any(|x| x == t) && !tools.iter().any(|x| x == t) {
                    tools.push(t.to_string());
                }
            }
        }
        tools.sort_by_key(|t| all.iter().position(|x| x == t).unwrap_or(usize::MAX));
        Self {
            enabled: r.enabled,
            port: r.port.unwrap_or(47474),
            tools,
            ask: r.ask.unwrap_or_else(|| vec![MCP_SEND[0].to_string()]),
            accounts: r.accounts,
            folders: r.folders,
            per_hour: r.per_hour.unwrap_or(0),
            send_per_hour: r.send_per_hour.unwrap_or(10),
            save_dir: r.save_dir.unwrap_or_default(),
            oauth: r.oauth.unwrap_or(true),
            seen: all,
        }
    }
}

/// Mailboxes and folders a notification channel or an AI connection covers:
/// account id -> folder paths. An account not listed is not covered.
pub type Scope = std::collections::BTreeMap<String, Vec<String>>;

/// True if `scope` covers this folder of this account.
pub fn covers(scope: &Scope, account_id: &str, folder: &str) -> bool {
    scope
        .get(account_id)
        .is_some_and(|f| f.iter().any(|p| p == folder))
}

/// Somewhere news of new mail is sent. Its token or webhook address is a
/// secret kept apart ("channel:<id>"), like account passwords.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Channel {
    pub id: String,
    /// "telegram" | "discord" | "slack" | "ntfy" | "pushover" | "gotify" | "webhook"
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    /// Telegram chat id; Pushover user key.
    pub target: String,
    /// ntfy or Gotify server address.
    pub server: String,
    /// ntfy topic.
    pub topic: String,
    /// The text sent, with {from}, {subject}, {preview}, {ai}…; the first line
    /// is the title where the service has one.
    pub template: String,
    pub scope: Scope,
    /// Who fills {ai}: empty: no AI; "*": the connections in their order; an
    /// id: that connection first, then the rest in order.
    pub ai: String,
    /// What the AI is asked to do with each message for {ai}.
    pub ai_prompt: String,
}

/// An AI service reached over its HTTP API. The key is a secret ("ai:<id>").
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AiConnection {
    pub id: String,
    pub name: String,
    /// "anthropic" (Messages API) | "openai" (chat completions, also OpenRouter, Ollama, LM Studio…)
    pub api: String,
    /// Base address, e.g. https://api.anthropic.com or https://api.openai.com/v1
    pub url: String,
    pub model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            language: "auto".into(),
            sync_interval_min: 3,
            notifications: true,
            load_remote_images: false,
            initial_sync_count: 300,
            close_to_tray: true,
            minimize_to_tray: false,
            show_info_panel: true,
            dark_mail_body: true,
            hardware_acceleration: false,
            google_client_id: String::new(),
            google_client_secret: String::new(),
            push_mail: true,
            tray_animation: true,
            blocked_senders: Vec::new(),
            desktop_scope: None,
            channels: Vec::new(),
            ai: Vec::new(),
            mcp: McpSettings::default(),
            templates: Vec::new(),
            offline_days: 0,
            labels: Vec::new(),
            ai_scope: Scope::new(),
            ai_rules: Vec::new(),
            digests: Vec::new(),
            update_check: "daily".into(),
            update_install: "ask".into(),
        }
    }
}

/// Raw text of a message as it came from the server, for "View source".
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSource {
    pub text: String,
    /// The whole message, in bytes.
    pub size: usize,
    /// Only the start of a very large message is shown.
    pub truncated: bool,
}

/// The header block as the server has it, for "Properties" and "Headers".
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageHeaders {
    pub raw: String,
    /// Size of the whole message on the server, in bytes.
    pub size: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockResult {
    pub settings: Settings,
    /// Inbox messages from this sender that went to Spam right away.
    pub moved: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub account_id: String,
    /// "idle" | "syncing" | "error"
    pub state: &'static str,
    pub error: Option<String>,
    pub last_sync: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ComposeMode {
    New,
    Reply,
    ReplyAll,
    Forward,
    /// Go on with a draft from the Drafts folder.
    Draft,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposeRequest {
    pub mode: ComposeMode,
    pub message_id: Option<i64>,
    pub to: Option<String>,
    /// A new message from this account rather than the default one.
    pub account_id: Option<String>,
    /// Text to start with (an AI's draft of the reply), HTML.
    #[serde(default)]
    pub prefill: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAttachment {
    pub path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposeInit {
    pub mode: ComposeMode,
    pub account_id: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub html: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub source_message_id: Option<i64>,
    /// Attachments of the source message that may go along (a forward)…
    pub forward_attachments: Vec<AttachmentInfo>,
    /// …and those of them ticked.
    pub forward_selected: Vec<usize>,
    /// Files already attached (a draft being continued).
    pub attachments: Vec<LocalAttachment>,
    /// Sending marks the source message as answered.
    pub replied: bool,
    /// The draft's Message-ID: each saved version replaces the one before.
    pub draft_id: String,
    /// The draft is in the Drafts folder already.
    pub on_server: bool,
    /// OpenPGP as the letter starts: a reply to an encrypted letter is encrypted.
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub encrypt: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingMessage {
    pub account_id: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub html: String,
    pub attachments: Vec<LocalAttachment>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub source_message_id: Option<i64>,
    pub forward_attachments: Vec<usize>,
    pub replied: bool,
    /// The draft of this message, removed from Drafts once it is sent.
    #[serde(default)]
    pub draft_id: Option<String>,
    /// OpenPGP: sign it with the mailbox's key; encrypt it to every recipient
    /// (its draft then stays on this computer, not in Drafts on the server).
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub encrypt: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Contact {
    pub name: String,
    pub address: String,
}

/// An address or phone number with its kind: "home", "work", "mobile",
/// "other" or "" (none given).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Labeled {
    pub value: String,
    pub label: String,
}

/// Someone in the address book.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    /// The address book: "local", or a CardDAV one's id.
    pub book: String,
    /// As shown: "Olena Koval".
    pub name: String,
    pub first: String,
    pub last: String,
    pub emails: Vec<Labeled>,
    pub phones: Vec<Labeled>,
    pub org: String,
    pub title: String,
    /// 1990-04-12, or --04-12 without the year.
    pub birthday: String,
    pub address: String,
    pub url: String,
    pub note: String,
    /// A small picture, data:image/…;base64,…
    pub photo: String,
    /// Unix ms of the last change here.
    pub updated: i64,
    /// The card's UID.
    pub uid: String,
    /// CardDAV: where the card is on the server, its version, and the card as
    /// the server has it (lines Vistivka does not edit are kept from it).
    pub href: String,
    pub etag: String,
    pub vcard: String,
    /// Changed here, not yet on the server.
    pub dirty: bool,
}

/// An address book: the local one, or one on a CardDAV server.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AddressBook {
    pub id: String,
    pub name: String,
    /// The address book's address on the server; "" for the local one.
    pub url: String,
    pub user: String,
    /// The password is this mail account's (else it is kept as "carddav:<id>").
    pub account: Option<String>,
    /// Unix ms of the last sync, and what went wrong in it.
    pub synced: Option<i64>,
    pub error: Option<String>,
    /// The server refuses changes.
    pub read_only: bool,
}

/// A calendar: the local one, or one on a CalDAV server.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalendarInfo {
    pub id: String,
    /// "" for the local one (shown translated).
    pub name: String,
    pub color: String,
    /// Its events are not shown (and not reminded of).
    pub hidden: bool,
    /// The calendar's address on the server; "" for the local one.
    pub url: String,
    pub user: String,
    /// The password is this mail account's (else it is kept as "caldav:<id>").
    pub account: Option<String>,
    pub synced: Option<i64>,
    pub error: Option<String>,
    pub read_only: bool,
}

/// Event payload: something in the local cache changed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataChanged {
    pub account_id: Option<String>,
    pub folders: bool,
    pub messages: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_repeats_from_its_time_to_its_end() {
        let d = |time: &str, every: u32, until: &str| Digest {
            time: time.into(),
            every,
            until: until.into(),
            ..Default::default()
        };
        assert_eq!(d("09:00", 0, "18:00").slots(), vec![540]);
        let s = d("08:00", 15, "15:00").slots();
        assert_eq!(
            (s.len(), s[0], s[1], *s.last().unwrap()),
            (29, 480, 495, 900)
        );
        // The end need not fall on a repeat.
        assert_eq!(d("08:00", 120, "13:00").slots(), vec![480, 600, 720]);
        // An end before the start, or a broken time: once.
        assert_eq!(d("18:00", 30, "08:00").slots(), vec![1080]);
        assert_eq!(d("8", 30, "18:00").slots(), Vec::<u32>::new());
    }
}
