import type {
  Account,
  AccountInput,
  AddressBook,
  AiConnection,
  AiModel,
  AiRule,
  AskAnswer,
  ChatInfo,
  ChatPlace,
  ChatTurn,
  AutoConfig,
  Autostart,
  BlockResult,
  CacheSize,
  CalendarInfo,
  CalEvent,
  Channel,
  ComposeInit,
  ComposeKeys,
  ComposeRequest,
  Contact,
  ContactsView,
  DataChoice,
  DataInfo,
  EventView,
  Files,
  Folder,
  ForeignAccount,
  FoundBook,
  ImportFile,
  ImportResult,
  Invite,
  KeyInfo,
  LabelCount,
  ListRequest,
  LocalAttachment,
  McpAsk,
  McpCall,
  McpClient,
  McpGrant,
  McpStatus,
  MessageFull,
  MessageHeaders,
  MessageSource,
  MessageSummary,
  Note,
  OAuthInfo,
  OAuthResult,
  OAuthStart,
  Occurrence,
  OutboxItem,
  OutgoingMessage,
  Person,
  PgpImported,
  PgpOverview,
  PgpView,
  RelayStatus,
  LogEntry,
  LogQuery,
  RuleTest,
  SendResult,
  ServerFound,
  Settings,
  SyncStatus,
  TelegramChat,
  Template,
  TransferPreview,
  TransferProgress,
  UpdateInfo,
  UpdateSource,
  WaitingDraft,
} from "./types";
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

type Invoke = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
type Listen = (event: string, cb: (payload: unknown) => void) => Promise<() => void>;

let invokeImpl: Invoke;
let listenImpl: Listen;

async function backend(): Promise<{ invoke: Invoke; listen: Listen }> {
  if (!invokeImpl) {
    if (isTauri) {
      invokeImpl = tauriInvoke as Invoke;
      listenImpl = (event, cb) => tauriListen(event, (e) => cb(e.payload));
    } else {
      // Browser preview: demo data, no network.
      const mock = await import("./mock");
      invokeImpl = mock.invoke as Invoke;
      listenImpl = mock.listen;
    }
  }
  return { invoke: invokeImpl, listen: listenImpl };
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await backend();
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw new Error(typeof e === "string" ? e : ((e as Error)?.message ?? String(e)));
  }
}

export async function on<T>(event: string, cb: (payload: T) => void): Promise<() => void> {
  const { listen } = await backend();
  return listen(event, (p) => cb(p as T));
}

export const api = {
  platform: () => call<"windows" | "macos" | "linux">("platform"),
  setUiLanguage: (lang: string) => call<void>("set_ui_language", { lang }),
  appQuit: () => call<void>("app_quit"),

  accountsList: () => call<Account[]>("accounts_list"),
  accountSave: (input: AccountInput) => call<Account>("account_save", { input }),
  accountDelete: (id: string) => call<void>("account_delete", { id }),
  accountCacheSize: (id: string) => call<CacheSize>("account_cache_size", { id }),
  /** Drop the account's downloaded mail here (not its Outbox) and download it again. */
  accountClearCache: (id: string) => call<void>("account_clear_cache", { id }),
  accountTest: (input: AccountInput) => call<void>("account_test", { input }),
  accountAutoconfig: (email: string) => call<AutoConfig>("account_autoconfig", { email }),
  accountSetDefault: (id: string) => call<void>("account_set_default", { id }),
  accountTrustSender: (accountId: string, address: string, trusted: boolean) =>
    call<Account>("account_trust_sender", { accountId, address, trusted }),
  accountsReorder: (ids: string[]) => call<void>("accounts_reorder", { ids }),

  oauthInfo: (imapHost: string) => call<OAuthInfo>("oauth_info", { imapHost }),
  oauthBegin: (provider: string, email: string) => call<OAuthStart>("oauth_begin", { provider, email }),
  oauthComplete: (flowId: string, input: string) => call<OAuthResult>("oauth_complete", { flowId, input }),
  oauthCancel: (flowId: string) => call<void>("oauth_cancel", { flowId }),

  foldersList: () => call<Folder[]>("folders_list"),
  messagesList: (req: ListRequest) => call<MessageSummary[]>("messages_list", { req }),
  /** `peek`: leave it unread (printing, saving, properties). */
  messageGet: (id: number, peek = false) => call<MessageFull>("message_get", { id, peek }),
  messageSource: (id: number) => call<MessageSource>("message_source", { id }),
  messageHeaders: (id: number) => call<MessageHeaders>("message_headers", { id }),
  messageSaveEml: (id: number) => call<string | null>("message_save_eml", { id }),
  messageSavePdf: (id: number, html: string) => call<string | null>("message_save_pdf", { id, html }),
  senderBlock: (entry: string, blocked: boolean) => call<BlockResult>("sender_block", { entry, blocked }),
  /** Mail from or to `address` in one mailbox (all of them without `accountId`). */
  history: (address: string, accountId?: string) => call<MessageSummary[]>("history", { address, accountId }),
  contactsSearch: (query: string) => call<Contact[]>("contacts_search", { query }),

  setSeen: (ids: number[], seen: boolean) => call<void>("messages_set_seen", { ids, seen }),
  setFlagged: (ids: number[], flagged: boolean) => call<void>("messages_set_flagged", { ids, flagged }),
  archive: (ids: number[]) => call<void>("messages_archive", { ids }),
  trash: (ids: number[]) => call<void>("messages_delete", { ids }),
  spam: (ids: number[]) => call<void>("messages_spam", { ids }),
  move: (ids: number[], accountId: string, path: string) => call<void>("messages_move", { ids, accountId, path }),

  attachmentSave: (messageId: number, index: number) => call<string | null>("attachment_save", { messageId, index }),
  attachmentOpen: (messageId: number, index: number) => call<void>("attachment_open", { messageId, index }),
  openExternal: (url: string) => call<void>("open_external", { url }),

  syncAll: () => call<void>("sync_all"),
  syncAccount: (accountId: string) => call<void>("sync_account", { accountId }),
  folderMarkRead: (accountId: string, path: string) => call<void>("folder_mark_read", { accountId, path }),
  folderEmpty: (accountId: string, path: string) => call<void>("folder_empty", { accountId, path }),
  syncFolder: (accountId: string, path: string) => call<void>("sync_folder", { accountId, path }),
  loadOlder: (accountId: string, path: string) => call<number>("load_older", { accountId, path }),
  syncStatus: () => call<SyncStatus[]>("sync_status"),

  composeOpen: (req: ComposeRequest) => call<void>("compose_open", { req }),
  composeInit: () => call<ComposeInit>("compose_init"),
  composePickFiles: () => call<LocalAttachment[]>("compose_pick_files"),
  composeSend: (msg: OutgoingMessage) => call<SendResult>("compose_send", { msg }),
  draftSave: (message: OutgoingMessage, elsewhere: string[]) => call<void>("draft_save", { message, elsewhere }),
  draftDiscard: (draftId: string, accounts: string[]) => call<void>("draft_discard", { draftId, accounts }),
  draftUnshare: (draftId: string, accounts: string[]) => call<void>("draft_unshare", { draftId, accounts }),
  draftsWaiting: () => call<WaitingDraft[]>("drafts_waiting"),
  draftOpenWaiting: (draftId: string) => call<void>("draft_open_waiting", { draftId }),
  searchServer: (query: string) => call<ServerFound>("search_server", { query }),
  messagesByIds: (ids: number[]) => call<MessageSummary[]>("messages_by_ids", { ids }),
  outboxList: () => call<OutboxItem[]>("outbox_list"),
  outboxDelete: (id: number) => call<void>("outbox_delete", { id }),
  outboxSend: (id: number) => call<void>("outbox_send", { id }),
  notifyTest: () => call<void>("notify_test"),
  autostartGet: () => call<Autostart>("autostart_get"),
  autostartSet: (on: boolean, hidden: boolean) => call<Autostart>("autostart_set", { on, hidden }),
  mainReady: () => call<void>("main_ready"),
  mcpStatus: () => call<McpStatus>("mcp_status"),
  mcpToken: (renew: boolean) => call<string>("mcp_token", { renew }),
  mcpActivity: () => call<McpCall[]>("mcp_activity"),
  contactsList: () => call<ContactsView>("contacts_list"),
  contactSave: (person: Person) => call<Person>("contact_save", { person }),
  contactsDelete: (ids: string[]) => call<void>("contacts_delete", { ids }),
  contactsImport: (book: string, file: string | null = null) =>
    call<{ added: number; updated: number } | null>("contacts_import", { book, file }),
  contactsExport: (ids: string[] | null, file: string | null = null) =>
    call<number | null>("contacts_export", { ids, file }),
  carddavDiscover: (url: string, user: string, password: string, account: string | null) =>
    call<FoundBook[]>("carddav_discover", { url, user, password, account }),
  carddavAdd: (book: AddressBook, password: string) => call<AddressBook>("carddav_add", { book, password }),
  carddavRemove: (id: string) => call<void>("carddav_remove", { id }),
  contactsSync: (id: string | null) => call<ContactsView>("contacts_sync", { id }),
  calendarList: () => call<CalendarInfo[]>("calendar_list"),
  calendarRange: (from: number, to: number) => call<Occurrence[]>("calendar_range", { from, to }),
  /** Events with all the words, each at its next occurrence (or its last, if all are past). */
  calendarSearch: (q: string, limit: number) => call<Occurrence[]>("calendar_search", { q, limit }),
  eventGet: (id: string) => call<EventView>("event_get", { id }),
  eventSave: (event: CalEvent) => call<CalEvent>("event_save", { event }),
  eventDelete: (id: string, of: string | null = null) => call<void>("event_delete", { id, of }),
  calendarSet: (calendar: CalendarInfo) => call<CalendarInfo[]>("calendar_set", { calendar }),
  calendarImport: (cal: string, file: string | null = null) =>
    call<{ added: number; updated: number } | null>("calendar_import", { cal, file }),
  calendarExport: (cal: string | null = null, file: string | null = null) =>
    call<number | null>("calendar_export", { cal, file }),
  inviteGet: (messageId: number) => call<Invite | null>("invite_get", { messageId }),
  inviteAnswer: (messageId: number, status: string, cal: string, reply: boolean) =>
    call<CalEvent | null>("invite_answer", { messageId, status, cal, reply }),
  caldavDiscover: (url: string, user: string, password: string, account: string | null) =>
    call<FoundBook[]>("caldav_discover", { url, user, password, account }),
  caldavAdd: (calendar: CalendarInfo, password: string) => call<CalendarInfo>("caldav_add", { calendar, password }),
  caldavRemove: (id: string) => call<void>("caldav_remove", { id }),
  calendarSync: (id: string | null) => call<CalendarInfo[]>("calendar_sync", { id }),
  pgpKeys: () => call<PgpOverview>("pgp_keys"),
  pgpSettings: (sign: boolean, autocrypt: boolean) => call<void>("pgp_settings", { sign, autocrypt }),
  pgpGenerate: (accountId: string) => call<KeyInfo>("pgp_generate", { accountId }),
  pgpImport: (text: string | null = null, file: string | null = null, source: string | null = null) =>
    call<PgpImported | null>("pgp_import", { text, file, source }),
  pgpUnlock: (fingerprint: string, password: string, remember: boolean) =>
    call<boolean>("pgp_unlock", { fingerprint, password, remember }),
  pgpDelete: (fingerprint: string) => call<void>("pgp_delete", { fingerprint }),
  pgpPublic: (fingerprint: string) => call<string>("pgp_public", { fingerprint }),
  pgpExport: (fingerprint: string, password: string | null = null, file: string | null = null) =>
    call<string | null>("pgp_export", { fingerprint, password, file }),
  pgpLookup: (email: string) => call<KeyInfo | null>("pgp_lookup", { email }),
  pgpCompose: (accountId: string, to: string, cc: string, bcc: string) =>
    call<ComposeKeys>("pgp_compose", { accountId, to, cc, bcc }),
  pgpOpen: (messageId: number) => call<PgpView>("pgp_open", { messageId }),
  updateCheck: () => call<UpdateInfo | null>("update_check"),
  updateInstall: () => call<void>("update_install"),
  updateSource: () => call<UpdateSource>("update_source"),
  mcpSaveDir: (pick: boolean) => call<string | null>("mcp_save_dir", { pick }),
  mcpGrants: () => call<McpGrant[]>("mcp_grants"),
  mcpRevoke: (id: string) => call<McpGrant[]>("mcp_revoke", { id }),
  mcpClients: () => call<McpClient[]>("mcp_clients"),
  mcpClientConnect: (key: string, on: boolean) => call<McpClient[]>("mcp_client_connect", { key, on }),
  mcpAsks: () => call<McpAsk[]>("mcp_asks"),
  mcpAnswer: (id: number, allow: boolean, always: boolean) => call<void>("mcp_answer", { id, allow, always }),

  transferExport: (settings: boolean, password: string | null) =>
    call<string | null>("transfer_export", { settings, password }),
  transferOpen: () => call<TransferPreview | null>("transfer_open"),
  transferImport: (path: string, accounts: string[], settings: boolean, password: string | null) =>
    call<ImportResult>("transfer_import", { path, accounts, settings, password }),
  foreignScan: () => call<ForeignAccount[]>("foreign_scan"),
  foreignScanFolder: () => call<ForeignAccount[] | null>("foreign_scan_folder"),
  foreignImport: (accounts: ForeignAccount[]) => call<ImportResult>("foreign_import", { accounts }),
  transferStatus: () => call<TransferProgress | null>("transfer_status"),
  transferCancel: () => call<void>("transfer_cancel"),
  transferReveal: () => call<void>("transfer_reveal"),
  mailExport: (accountId: string, folders: string[]) => call<string | null>("mail_export", { accountId, folders }),
  mailImportPick: (folder: boolean) => call<ImportFile[]>("mail_import_pick", { folder }),
  mailImport: (accountId: string, folder: string, files: string[]) =>
    call<string>("mail_import", { accountId, folder, files }),
  secretSet: (key: string, value: string) => call<void>("secret_set", { key, value }),
  secretsKnown: (keys: string[]) => call<string[]>("secrets_known", { keys }),
  /** `plain`: one short line to see the address and token work; otherwise a sample notification. */
  channelTest: (channel: Channel, secret: string | null, plain = false) =>
    call<void>("channel_test", { channel, secret, plain }),
  telegramChats: (channelId: string, token: string | null) =>
    call<TelegramChat[]>("telegram_chats", { channelId, token }),
  aiTest: (conn: AiConnection, secret: string | null) => call<string>("ai_test", { conn, secret }),
  aiModels: (conn: AiConnection, secret: string | null) => call<AiModel[]>("ai_models", { conn, secret }),
  relayStatus: () => call<Record<string, RelayStatus>>("relay_status"),

  dataInfo: () => call<DataInfo>("data_info"),
  dataOpen: () => call<void>("data_open"),
  dataChoose: () => call<DataChoice | null>("data_choose"),
  dataUse: (dir: string, carry: boolean) => call<DataInfo>("data_use", { dir, carry }),
  masterSet: (password: string) => call<DataInfo>("master_set", { password }),
  masterUnlock: (password: string) => call<boolean>("master_unlock", { password }),
  masterReset: () => call<DataInfo>("master_reset"),

  aiReply: (id: number, instruction: string, ai = "") => call<string>("ai_reply", { id, instruction, ai }),
  aiWrite: (instruction: string, draft: string, selection: string, sourceId: number | null, ai = "") =>
    call<string>("ai_write", { instruction, draft, selection, sourceId, ai }),
  /** About a letter (its files and correspondence too), one mailbox's mail or all mail; kept in `chat`. */
  aiAsk: (
    question: string,
    history: { question: string; answer: string }[],
    ai: string,
    place: ChatPlace,
    chat: string,
  ) => call<AskAnswer>("ai_ask", { question, history, ai, place, chat }),
  /** The files of these letters: from their cached bodies, else from the server's description of them. */
  messageFiles: (ids: number[]) => call<Files>("message_files", { ids }),
  aiNotes: (kind: string) => call<Note[]>("ai_notes", { kind }),
  aiDigestNow: (id: string) => call<Note>("ai_digest_now", { id }),
  /** A summary taken off the list: its issues go too. */
  aiNotesDrop: (digestId: string) => call<void>("ai_notes_drop", { digestId }),
  /** A place's chats, newest first. */
  aiChats: (place: ChatPlace) => call<ChatInfo[]>("ai_chats", { place }),
  aiChat: (place: ChatPlace, chat: string) => call<ChatTurn[]>("ai_chat", { place, chat }),
  aiChatDrop: (chat: string) => call<void>("ai_chat_drop", { chat }),
  aiLogList: (query: LogQuery) => call<LogEntry[]>("ai_log_list", { query }),
  /** What AI did with this letter. */
  aiLogFor: (id: number) => call<LogEntry[]>("ai_log_for", { id }),
  /** The letter a journal line is about, wherever it is now; null when it is not cached. */
  aiLogLetter: (id: number) => call<number | null>("ai_log_letter", { id }),
  aiLogUndo: (id: number) => call<LogEntry>("ai_log_undo", { id }),
  /** Lines taken off; none given: the whole journal. */
  aiLogDelete: (ids: number[] | null) => call<void>("ai_log_delete", { ids }),
  aiNoteDelete: (id: number) => call<void>("ai_note_delete", { id }),
  aiRuleTest: (rule: AiRule, messageId: number) => call<RuleTest>("ai_rule_test", { rule, messageId }),
  aiRuleRun: (ruleId: string, count: number) => call<number>("ai_rule_run", { ruleId, count }),
  labelsSet: (ids: number[], label: string, on: boolean) => call<void>("labels_set", { ids, label, on }),
  labelCounts: () => call<LabelCount[]>("label_counts"),

  templateSave: (template: Template) => call<Settings>("template_save", { template }),
  templateDelete: (id: string) => call<Settings>("template_delete", { id }),
  /** Bring up the main window with the settings open at this section. */
  openSettings: (section: string) => call<void>("open_settings", { section }),

  settingsGet: () => call<Settings>("settings_get"),
  settingsSet: (settings: Settings) => call<void>("settings_set", { settings }),
};
