import type { Lang } from "../i18n";

export type Security = "ssl" | "starttls" | "none";

export interface ServerConfig {
  host: string;
  port: number;
  security: Security;
  username: string;
}

export interface Account {
  id: string;
  email: string;
  /** Label shown in the sidebar */
  name: string;
  /** Sender name for outgoing mail */
  displayName: string;
  color: string;
  imap: ServerConfig;
  smtp: ServerConfig;
  signature: string;
  saveSent: boolean;
  enabled: boolean;
  isDefault: boolean;
  /** OAuth provider ("google") when the account signs in through the browser; null = password */
  oauth: string | null;
  /** Senders (lowercase) whose remote images load without asking */
  trustedSenders: string[];
}

export interface AccountInput extends Omit<Account, "id" | "isDefault"> {
  id?: string;
  /** Empty = keep the stored password */
  password: string;
  /** Finished browser sign-in whose tokens to store */
  oauthFlow?: string | null;
}

export interface OAuthInfo {
  provider: "google" | null;
  /** An OAuth client is configured (in settings or built in) */
  ready: boolean;
  builtin: boolean;
}

export interface OAuthStart {
  flowId: string;
  url: string;
}

export interface OAuthResult {
  flowId: string;
  ok: boolean;
  email: string | null;
  error: string | null;
}

export interface AutoConfig {
  imap: ServerConfig;
  smtp: ServerConfig;
  source: "preset" | "ispdb" | "guess";
  note?: string;
}

export type FolderRole = "inbox" | "sent" | "drafts" | "trash" | "junk" | "archive" | "all" | "flagged" | "important";

export interface Folder {
  accountId: string;
  path: string;
  name: string;
  role: FolderRole | null;
  selectable: boolean;
  unseen: number;
  total: number;
  depth: number;
}

export interface Addr {
  name: string;
  address: string;
}

export interface MessageSummary {
  id: number;
  accountId: string;
  folder: string;
  uid: number;
  subject: string;
  from: Addr;
  to: Addr[];
  date: number;
  seen: boolean;
  flagged: boolean;
  answered: boolean;
  hasAttachments: boolean;
  preview: string;
  /** Ids of the user's labels on it. */
  labels: string[];
}

export interface AttachmentInfo {
  index: number;
  filename: string;
  contentType: string;
  size: number;
}

export interface MessageFull extends MessageSummary {
  cc: Addr[];
  replyTo: Addr[];
  messageId: string;
  html: string | null;
  text: string | null;
  attachments: AttachmentInfo[];
  hasRemoteContent: boolean;
  /** It holds an invitation (see `inviteGet`). */
  invite?: boolean;
  /** OpenPGP: "encrypted", "signed", "key" or "" (see `pgpOpen`). */
  pgp?: string;
}

export type View =
  | { type: "allInbox" }
  | { type: "unread" }
  | { type: "flagged" }
  | { type: "junk" }
  | { type: "outbox" }
  | { type: "folder"; accountId: string; path: string }
  | { type: "label"; id: string };

export interface ListRequest {
  view: View;
  search: string;
  limit: number;
}

export interface Settings {
  theme: "system" | "dark" | "light";
  language: "auto" | Lang;
  syncIntervalMin: number;
  notifications: boolean;
  loadRemoteImages: boolean;
  initialSyncCount: number;
  closeToTray: boolean;
  /** Minimize hides the window in the tray. */
  minimizeToTray: boolean;
  showInfoPanel: boolean;
  darkMailBody: boolean;
  hardwareAcceleration: boolean;
  googleClientId: string;
  googleClientSecret: string;
  pushMail: boolean;
  trayAnimation: boolean;
  /** "name@example.com" or "@example.com": their inbox mail goes to Spam. */
  blockedSenders: string[];
  /** Mailboxes and folders the system notifications cover; null: every inbox. */
  desktopScope: Scope | null;
  /** Telegram, Discord, ntfy… that hear of new mail. */
  channels: Channel[];
  /** AI services new mail may be given to. */
  ai: AiConnection[];
  mcp: McpSettings;
  /** Ready-made letters for the compose window. */
  templates: Template[];
  /** Messages of this many last days are downloaded whole (offline reading, text search); 0: only opened ones. */
  offlineDays: number;
  /** Coloured tags on messages. */
  labels: Label[];
  /** Mailboxes and folders the AI connections may read on their own. */
  aiScope: Scope;
  /** New mail sorted by an AI's answer. */
  aiRules: AiRule[];
  /** The daily summary an AI writes. */
  /** Each made on its own days and time; when two are due at once, in this order. */
  digests: Digest[];
  /** How often to look for a newer version. */
  updateCheck: "daily" | "weekly" | "never";
  /** A newer version: installed on a click, or by itself while the window is in the tray or on quitting. */
  updateInstall: "ask" | "auto";
}

export interface Label {
  id: string;
  name: string;
  color: string;
}

/** "Ask the AI <question> about each new message; if it answers X, do Y." */
export interface AiRule {
  id: string;
  name: string;
  enabled: boolean;
  /** "": the default connection. */
  ai: string;
  /** Folders whose new mail it looks at. */
  scope: Scope;
  question: string;
  outcomes: RuleOutcome[];
}

export interface RuleOutcome {
  /** The answer; "*": any other. */
  answer: string;
  label: string;
  /** "" | "archive" | "junk" | "trash" | "name:<folder>" */
  folder: string;
  read: boolean;
  flag: boolean;
  notify: boolean;
  channel: string;
}

export interface Digest {
  id: string;
  /** Empty: "Mail summary". */
  name: string;
  enabled: boolean;
  /** "HH:MM", local. */
  time: string;
  /** Minutes between repeats from `time` until `until`; 0: once a day. */
  every: number;
  until: string;
  /** 1 = Monday … 7 = Sunday. */
  days: number[];
  ai: string;
  /** Folders summarized; empty: those the connection may read. */
  scope: Scope;
  desktop: boolean;
  channels: string[];
  prompt: string;
}

/** A file of a letter. `index` is its place among the letter's attachments once the letter has been read;
 * until then it is found by name. */
export interface FileRef {
  messageId: number;
  index: number | null;
  name: string;
  mime: string;
  size: number;
}

export interface Files {
  files: FileRef[];
  /** Letters with files the server could not be asked about now. */
  missing: number;
}

/** Something an AI wrote: an issue of a summary. */
export interface Note {
  id: number;
  kind: string;
  created: number;
  title: string;
  text: string;
  refs: number[];
  /** The summary that wrote it. */
  digestId: string;
}

/** What an AI chat is about: a letter, else one mailbox, else all mail. */
export interface ChatPlace {
  messageId: number | null;
  accountId: string | null;
}

/** A chat in its place's list: titled by its first question. */
export interface ChatInfo {
  id: string;
  title: string;
  updated: number;
}

/** A question and answer kept in an AI chat. */
export interface ChatTurn {
  question: string;
  answer: string;
  messages: MessageSummary[];
  searched: string;
}

export interface AskAnswer {
  text: string;
  messages: MessageSummary[];
  searched: string;
}

/** A line of the AI journal: what an AI rule or an AI program did with a letter. */
export interface LogEntry {
  id: number;
  at: number;
  /** "rule": one of the AI rules; "mcp": an AI program through the MCP server. */
  by: "rule" | "mcp";
  /** The rule's id, or the program's name. */
  who: string;
  /** The rule's name at the time. */
  whoName: string;
  /** The AI connection that answered (rules). */
  ai: string;
  accountId: string;
  /** Where the letter was. */
  folder: string;
  from: string;
  subject: string;
  answer: string;
  /** "read", "unread", "flag", "unflag", "label:<id>", "unlabel:<id>", "move:<path>", "trash:<path>", "deleted",
   *  "notify", "channel:<id>", "draft", "compose", "send", "save". */
  actions: string[];
  error: string | null;
  undone: boolean;
}

export interface LogQuery {
  search?: string;
  who?: string;
  errors?: boolean;
  before?: number | null;
  limit: number;
}

export interface RuleTest {
  answer: string;
  outcome: number | null;
}

export interface LabelCount {
  id: string;
  total: number;
  unseen: number;
}

/** A ready-made letter; {to}, {toFirst}, {me}, {date} are filled in on insertion. */
export interface Template {
  id: string;
  name: string;
  /** Used when the letter has no subject yet. */
  subject: string;
  html: string;
}

/** AI programs reaching the mail through Vistivka (MCP). */
export interface McpSettings {
  enabled: boolean;
  port: number;
  /** The tools AI programs may use. */
  tools: string[];
  /** Of the changing ones, those that wait for the user's OK. */
  ask: string[];
  /** Mailboxes it sees; null: every one. */
  accounts: string[] | null;
  /** Only these folders (then `accounts` is not used); null: whole mailboxes. */
  folders: Scope | null;
  /** Requests an hour, 0: no limit. */
  perHour: number;
  /** Messages sent an hour, 0: no limit. */
  sendPerHour: number;
  /** Where save_attachment puts files; "": Downloads/Vistivka. */
  saveDir: string;
  /** Programs may connect by signing in (OAuth), confirmed in Vistivka. */
  oauth: boolean;
  /** Tools the user has seen in the settings (new ones are offered once). */
  seen: string[];
}

export const MCP_READ = [
  "list_accounts",
  "list_folders",
  "search_messages",
  "get_message",
  "get_thread",
  "get_attachment",
  "list_labels",
  "search_contacts",
];
export const MCP_ORGANIZE = [
  "mark_messages",
  "move_messages",
  "delete_messages",
  "label_messages",
  "create_draft",
  "save_attachment",
];
export const MCP_SEND = ["send_message"];
export const MCP_ALL = [...MCP_READ, ...MCP_ORGANIZE, ...MCP_SEND];
/** Changes the user may want to approve one by one (a draft is approved by sending it). */
export const MCP_ASKABLE = [
  "mark_messages",
  "move_messages",
  "delete_messages",
  "label_messages",
  "save_attachment",
  "send_message",
];

/** A newer version on the update address. */
export interface UpdateInfo {
  current: string;
  version: string;
  /** Unix ms */
  date: number | null;
  notes: string;
}

export interface UpdateSource {
  current: string;
  /** Where latest.json is looked for. */
  address: string;
  /** Unix ms of the last successful check. */
  checked: number | null;
  /** A version downloaded and waiting to be installed by itself. */
  ready: string | null;
}

/** A program connected by signing in (OAuth). */
export interface McpGrant {
  id: string;
  name: string;
  /** Unix ms */
  created: number;
  used: number;
}

/** An AI program Vistivka can set up by itself. */
export interface McpClient {
  key: "desktop" | "cursor";
  name: string;
  installed: boolean;
  connected: boolean;
  path: string;
}

/** A change an AI program wants, waiting for the user's OK. */
export interface McpAsk {
  id: number;
  client: string;
  tool: string;
  /** "subject — sender" of the first messages (save_attachment: the files); count: all of them. */
  messages: string[];
  count: number;
  read: boolean | null;
  flagged: boolean | null;
  /** move: the folder; save_attachment: the folder on disk; connect: where the program gets the answer. */
  target: string | null;
  /** label_messages */
  label: string | null;
  on: boolean | null;
  from: string | null;
  to: string | null;
  cc: string | null;
  bcc: string | null;
  subject: string | null;
  body: string | null;
  /** Unix ms: unanswered by then is a no. */
  expires: number;
}

export interface McpStatus {
  running: boolean;
  port: number;
  /** "port-busy" | "locked" | a message */
  error: string | null;
  /** This program, for clients that start it with --mcp. */
  exe: string;
}

export interface McpCall {
  at: number;
  client: string;
  tool: string;
  detail: string;
  count: number | null;
  error: string | null;
}

/** Account id -> folder paths. */
export type Scope = Record<string, string[]>;

export type ChannelKind = "telegram" | "discord" | "slack" | "ntfy" | "pushover" | "gotify" | "webhook";

export interface Channel {
  id: string;
  kind: ChannelKind;
  name: string;
  enabled: boolean;
  /** Telegram chat id; Pushover user key. */
  target: string;
  /** ntfy or Gotify server. */
  server: string;
  /** ntfy topic. */
  topic: string;
  template: string;
  scope: Scope;
  /** Who fills {ai}: "" no AI; "*" the connections in their order; an id: that one first, then the rest. */
  ai: string;
  /** What the AI is asked to do with each message for {ai}; "": a short summary. */
  aiPrompt: string;
}

export type AiApi = "anthropic" | "openai";

/** One AI service. The list's order is the order they are tried in. */
export interface AiConnection {
  id: string;
  name: string;
  api: AiApi;
  url: string;
  model: string;
}

/** A model an AI service offers: its id and the name people see. */
export interface AiModel {
  id: string;
  name: string;
}

/** An account in a Vistivka transfer file. */
export interface FileAccount {
  id: string;
  email: string;
  name: string;
  color: string;
  /** A mailbox with this address is already here. */
  exists: boolean;
}

export interface TransferPreview {
  path: string;
  exported: string;
  accounts: FileAccount[];
  settings: boolean;
  secrets: boolean;
}

export interface ImportResult {
  added: string[];
  skipped: string[];
  needPassword: string[];
  settings: boolean;
}

/** An account found in another mail program (Thunderbird). */
export interface ForeignAccount {
  key: string;
  source: string;
  profile: string;
  email: string;
  name: string;
  displayName: string;
  imap: ServerConfig;
  smtp: ServerConfig;
  oauth: string | null;
  signature: string;
  exists: boolean;
  problem: string | null;
}

export interface ImportFile {
  path: string;
  name: string;
  size: number;
  kind: "mbox" | "eml";
}

/** A running (or finished) mail export or import. */
export interface TransferProgress {
  job: string;
  kind: "export" | "import";
  state: "running" | "done" | "cancelled" | "error";
  accountId: string;
  current: string;
  done: number;
  skipped: number;
  failed: number;
  total: number;
  bytes: number;
  totalBytes: number;
  error: string | null;
  path: string | null;
  folder: string | null;
}

/** Start with the system (kept by the OS, per computer). */
export interface Autostart {
  on: boolean;
  /** Start in the tray, without the window. */
  hidden: boolean;
}

export interface RelayStatus {
  lastOk: number | null;
  lastError: string | null;
  errorAt: number | null;
}

export interface TelegramChat {
  id: string;
  title: string;
}

export interface MessageSource {
  text: string;
  size: number;
  truncated: boolean;
}

export interface MessageHeaders {
  raw: string;
  size: number;
}

export interface BlockResult {
  settings: Settings;
  moved: number;
}

export interface SyncStatus {
  accountId: string;
  state: "idle" | "syncing" | "error";
  error: string | null;
  lastSync: number | null;
}

/** "draft": go on with a draft from the Drafts folder. */
export type ComposeMode = "new" | "reply" | "replyAll" | "forward" | "draft";

export interface ComposeRequest {
  /** Text to start with (an AI's draft of the reply), HTML. */
  prefill?: string;
  mode: ComposeMode;
  messageId?: number;
  to?: string;
  /** A new message from this account rather than the default one. */
  accountId?: string;
}

export interface LocalAttachment {
  path: string;
  name: string;
  size: number;
}

export interface ComposeInit {
  mode: ComposeMode;
  accountId: string;
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  html: string;
  inReplyTo: string | null;
  references: string | null;
  sourceMessageId: number | null;
  /** Attachments of the source message that may go along (a forward)… */
  forwardAttachments: AttachmentInfo[];
  /** …and those ticked. */
  forwardSelected: number[];
  /** Files already attached (a draft being continued). */
  attachments: LocalAttachment[];
  /** Sending marks the source message as answered. */
  replied: boolean;
  /** The draft's Message-ID: each saved version replaces the one before. */
  draftId: string;
  /** The draft is in the Drafts folder already. */
  onServer: boolean;
  /** OpenPGP as the letter starts (an answer to an encrypted letter is encrypted). */
  sign?: boolean;
  encrypt?: boolean;
}

/** A draft kept on this computer only (the server was out of reach). */
export interface WaitingDraft {
  draftId: string;
  accountId: string;
  subject: string;
  to: string;
  updated: number;
  error: string | null;
}

export interface DraftPushed {
  draftId: string;
  accountId: string;
  ok: boolean;
  /** Not reached: no connection (rather than a server that said no). */
  offline: boolean;
  error: string | null;
}

export interface SearchFailure {
  accountId: string;
  email: string;
  error: string;
  /** No connection at all (rather than a server that said no). */
  offline: boolean;
}

/** The server's search as the list shows it. */
export interface ServerSearch {
  query: string;
  busy: boolean;
  /** Found messages (cached now), newest first. */
  ids: number[];
  truncated: boolean;
  failed: SearchFailure[];
  /** The search itself failed. */
  error: string | null;
}

export interface ServerFound {
  messages: MessageSummary[];
  /** Some folder had more matches than were loaded. */
  truncated: boolean;
  failed: SearchFailure[];
}

/** A message waiting in the local outbox (the server was out of reach). */
export interface OutboxItem {
  id: number;
  accountId: string;
  subject: string;
  to: string;
  created: number;
  attempts: number;
  error: string | null;
  /** Refused by the server: no automatic retries. */
  failed: boolean;
}

export interface SendResult {
  queued: boolean;
}

/** Where accounts, settings and (with a master password) passwords are kept. */
export interface DataInfo {
  dir: string;
  isDefault: boolean;
  master: "none" | "locked" | "set";
  /** Folder of the mail cache in use. */
  mailDir: string;
  /** Bytes it takes on disk. */
  mailSize: number;
  /** The cache is this computer's own, not the data folder's. */
  mailLocal: boolean;
  /** Computer using the data folder's mail meanwhile; null with mailLocal: the folder is not writable. */
  mailBusyBy: string | null;
}

/** An account's downloaded mail on this computer (roughly). */
export interface CacheSize {
  bytes: number;
  messages: number;
}

/** A folder the user picked for the data. */
export interface DataChoice {
  dir: string;
  /** Accounts already in it, if it holds Vistivka data. */
  accounts: number | null;
  same: boolean;
}

export interface OutgoingMessage {
  accountId: string;
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  html: string;
  attachments: LocalAttachment[];
  inReplyTo: string | null;
  references: string | null;
  sourceMessageId: number | null;
  /** indexes of original attachments to include when forwarding */
  forwardAttachments: number[];
  replied: boolean;
  /** The draft of this message. */
  draftId?: string | null;
  /** OpenPGP: sign with the mailbox's key; encrypt to every recipient. */
  sign?: boolean;
  encrypt?: boolean;
}

/** An OpenPGP key, one's own (with its secret key) or someone else's. */
export interface KeyInfo {
  fingerprint: string;
  userIds: string[];
  emails: string[];
  name: string;
  created: number;
  expires: number | null;
  revoked: boolean;
  expired: boolean;
  algorithm: string;
  canEncrypt: boolean;
  canSign: boolean;
  secret: boolean;
  /** A secret key whose password is not known now. */
  locked: boolean;
  source: string;
  added: number;
}

export interface PgpOverview {
  keys: KeyInfo[];
  sign: boolean;
  autocrypt: boolean;
}

export interface PgpImported {
  added: number;
  updated: number;
  keys: KeyInfo[];
}

export interface ComposeKeys {
  own: KeyInfo | null;
  missing: string[];
  signDefault: boolean;
}

export interface SigView {
  status: "good" | "bad" | "unknown";
  key: KeyInfo | null;
  keyId: string;
  created: number | null;
  senderOk: boolean;
}

/** A letter's OpenPGP, opened. */
export interface PgpView {
  encrypted: boolean;
  problem: "" | "locked" | "no-key" | "broken";
  detail: string;
  key: KeyInfo | null;
  html: string | null;
  text: string | null;
  attachments: AttachmentInfo[];
  hasRemote: boolean;
  subject: string | null;
  signatures: SigView[];
  found: { key: KeyInfo; armored: string; known: boolean }[];
}

export interface Contact {
  name: string;
  address: string;
}

/** "home" | "work" | "mobile" | "other" | "" */
export interface Labeled {
  value: string;
  label: string;
}

/** Someone in the address book. */
export interface Person {
  id: string;
  /** "local" or a CardDAV address book's id. */
  book: string;
  name: string;
  first: string;
  last: string;
  emails: Labeled[];
  phones: Labeled[];
  org: string;
  title: string;
  /** 1990-04-12, or --04-12 without the year */
  birthday: string;
  address: string;
  url: string;
  note: string;
  /** data:image/…;base64,… */
  photo: string;
  updated: number;
  uid: string;
  href: string;
  etag: string;
  /** Changed here, not yet on the server. */
  dirty: boolean;
}

export interface AddressBook {
  id: string;
  name: string;
  url: string;
  user: string;
  /** The password is this mail account's. */
  account: string | null;
  synced: number | null;
  error: string | null;
  readOnly: boolean;
}

export interface ContactsView {
  books: AddressBook[];
  people: Person[];
}

export interface FoundBook {
  url: string;
  name: string;
  readOnly: boolean;
  /** A calendar's color, if the server says. */
  color?: string | null;
}

export interface CalendarInfo {
  id: string;
  /** "" for the local one (shown translated). */
  name: string;
  color: string;
  hidden: boolean;
  url: string;
  user: string;
  account: string | null;
  synced: number | null;
  error: string | null;
  readOnly: boolean;
}

export interface Attendee {
  email: string;
  name: string;
  /** needs-action, accepted, declined, tentative */
  status: string;
}

export interface MovedOccurrence {
  of: string;
  start: string;
  end: string;
  summary: string;
  location: string;
  cancelled: boolean;
}

/** An event. Times: "2026-12-11" (a whole day), "2026-12-11T10:00:00" in
 * `tz` (IANA; "" is this computer's), or "2026-12-11T08:00:00Z". */
export interface CalEvent {
  id: string;
  cal: string;
  uid: string;
  summary: string;
  location: string;
  description: string;
  url: string;
  allDay: boolean;
  start: string;
  /** Exclusive: a one-day event ends the next day. */
  end: string;
  tz: string;
  rrule: string;
  exdates: string[];
  moved: MovedOccurrence[];
  /** Minutes before the start. */
  alarms: number[];
  status: string;
  organizer: Attendee | null;
  attendees: Attendee[];
  sequence: number;
  updated: number;
  href: string;
  etag: string;
  ics: string;
  dirty: boolean;
}

export interface EventView extends CalEvent {
  startMs: number | null;
  endMs: number | null;
}

/** One occurrence in a window (Unix ms). */
export interface Occurrence {
  id: string;
  /** Which occurrence of a repeating event; "" if it does not repeat. */
  of: string;
  cal: string;
  summary: string;
  location: string;
  allDay: boolean;
  start: number;
  end: number;
  repeats: boolean;
  alarms: number[];
}

export interface Invite {
  /** REQUEST, CANCEL, REPLY, PUBLISH… */
  method: string;
  event: CalEvent;
  me: Attendee | null;
  saved: CalEvent | null;
  clashes: Occurrence[];
  startMs: number | null;
  endMs: number | null;
}
