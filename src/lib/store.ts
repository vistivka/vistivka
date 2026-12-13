import { create } from "zustand";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { resolveLang, translate, type Key, type Lang } from "../i18n";
import { api, isTauri, on } from "./api";
import { MCP_ALL, MCP_READ } from "./types";
import type {
  LabelCount,
  Note,
  UpdateInfo,
  ContactsView,
  CalendarInfo,
  Person,
  McpAsk,
  McpCall,
  Account,
  ComposeMode,
  DataInfo,
  Folder,
  MessageFull,
  MessageSummary,
  OutboxItem,
  ServerSearch,
  Settings,
  SyncStatus,
  TransferProgress,
  View,
  WaitingDraft,
} from "./types";

export type Module = "mail" | "contacts" | "calendar" | "digest";
/** Where the search in the title bar looks. */
export type SearchKind = "mail" | "calendar" | "contacts" | "digest" | "journal";
export const SEARCH_KINDS: SearchKind[] = ["mail", "calendar", "contacts", "digest", "journal"];
const SEARCH_IN_KEY = "vistivka.searchIn";
function loadSearchIn(): SearchKind[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(SEARCH_IN_KEY) ?? "null");
    if (Array.isArray(v)) return SEARCH_KINDS.filter((k) => v.includes(k));
  } catch {
    /* the default */
  }
  return [...SEARCH_KINDS];
}
/** The search as one kind of thing uses it: nothing while that kind is not searched. */
export function searchFor(s: { search: string; searchIn: SearchKind[] }, kind: SearchKind): string {
  return s.searchIn.includes(kind) ? s.search.trim() : "";
}
/** What the "New" button makes. */
export type NewKind = "letter" | "event" | "contact";

export type Dialog = null | "accounts" | "settings" | "transfer" | "about" | "unlock" | "message" | "aiReply";
/** Tabs of the message dialog: properties, headers, source. */
export type InfoTab = "props" | "headers" | "source";
export interface ToastAction {
  label: string;
  run: () => void;
}
export type Platform = "windows" | "macos" | "linux";

/** An AI program's request as the activity list says it: marks in the user's language. */
export function mcpDetail(c: McpCall, t: (k: Key) => string): string {
  if (c.tool !== "mark_messages") return c.detail;
  const words: Record<string, Key> = {
    read: "ask.read",
    unread: "ask.unread",
    flagged: "ask.flagged",
    unflagged: "ask.unflagged",
  };
  return c.detail
    .split(", ")
    .map((w) => (words[w] ? t(words[w]) : w))
    .join(", ");
}

const DEFAULT_SETTINGS: Settings = {
  theme: "system",
  language: "auto",
  syncIntervalMin: 3,
  notifications: true,
  loadRemoteImages: false,
  initialSyncCount: 300,
  closeToTray: true,
  minimizeToTray: false,
  showInfoPanel: true,
  darkMailBody: true,
  hardwareAcceleration: false,
  googleClientId: "",
  googleClientSecret: "",
  pushMail: true,
  trayAnimation: true,
  blockedSenders: [],
  desktopScope: null,
  channels: [],
  ai: [],
  mcp: {
    enabled: false,
    port: 47474,
    tools: [...MCP_READ],
    ask: ["send_message"],
    accounts: null,
    folders: null,
    perHour: 0,
    sendPerHour: 10,
    saveDir: "",
    oauth: true,
    seen: [...MCP_ALL],
  },
  templates: [],
  offlineDays: 0,
  labels: [],
  aiScope: {},
  aiRules: [],
  digests: [],
  updateCheck: "daily",
  updateInstall: "ask",
};

const PAGE = 300;

/** A new person, before anything is filled in. */
export const EMPTY_PERSON: Person = {
  id: "",
  book: "local",
  name: "",
  first: "",
  last: "",
  emails: [],
  phones: [],
  org: "",
  title: "",
  birthday: "",
  address: "",
  url: "",
  note: "",
  photo: "",
  updated: 0,
  uid: "",
  href: "",
  etag: "",
  dirty: false,
};

interface State {
  ready: boolean;
  platform: Platform;
  lang: Lang;
  theme: "dark" | "light";
  settings: Settings;
  accounts: Account[];
  folders: Folder[];
  status: Record<string, SyncStatus>;

  view: View;
  search: string;
  /** The server's search for the current words (the whole history, full text). */
  server: ServerSearch | null;
  /** Drafts kept on this computer: the server was out of reach. */
  waitingDrafts: WaitingDraft[];
  unreadOnly: boolean;
  limit: number;
  messages: MessageSummary[];
  listLoading: boolean;
  loadingOlder: boolean;

  selected: number[];
  anchor: number | null;
  current: MessageFull | null;
  currentLoading: boolean;
  currentError: string | null;
  remoteAllowed: Record<number, boolean>;
  /** Messages waiting to be sent. */
  outbox: OutboxItem[];
  /** The issues of every summary, newest first, and the one shown. */
  notes: Note[];
  noteSel: number | null;
  /** The summary whose issues are listed. */
  digestSel: string | null;
  /** List a summary's issues and open its newest. */
  pickDigest(id: string): void;
  /** Issues the user has opened; the others count as new. */
  notesSeen: number[];
  /** Summaries shows the AI journal instead of an issue; the line to show in it. */
  journal: boolean;
  journalPick: number | null;
  showJournal(line?: number | null): void;
  /** Where the title bar's search looks. */
  searchIn: SearchKind[];
  setSearchIn(kinds: SearchKind[]): void;
  /** The search the message list was last loaded for. */
  listedFor: string;
  /** Summaries being made on request right now. */
  digestBusy: string[];
  makeDigest(id: string): Promise<void>;
  /** The data folder and master password state. */
  data: DataInfo | null;
  /** Messages carrying each label. */
  labelCounts: Record<string, LabelCount>;
  reloadLabels(): Promise<void>;
  /** Open a message in the reader wherever it is (an AI's answer points at it). */
  showMessage(id: number): void;
  /** The message an AI is to draft a reply to. */
  aiTarget: number | null;
  openAiReply(id: number): void;

  collapsed: Record<string, boolean>;
  dialog: Dialog;
  /** Changes AI programs wait to have approved, oldest first. */
  mcpAsks: McpAsk[];
  /** A newer version found by the daily check (installed only on a click). */
  update: UpdateInfo | null;
  /** What the main window shows: mail, the address book, or the calendar. */
  module: Module;
  /** The address book, once loaded. */
  contacts: ContactsView | null;
  /** The person to show when the address book opens. */
  contactFocus: string | null;
  setModule(m: Module, focus?: string | null): void;
  /** A new event or contact asked for from outside its pane; the pane opens its editor and clears it. */
  createRequest: "event" | "contact" | null;
  /** A new letter opens the compose window; an event or a contact opens its pane with an empty editor. */
  create(kind: NewKind): void;
  /** The calendars (the local one first), once loaded. */
  calendars: CalendarInfo[];
  /** Goes up when events changed, so the calendar views ask again. */
  calTick: number;
  /** The day (Unix ms) to show when the calendar opens. */
  calDate: number | null;
  /** An event to open in the calendar (found by the search); the pane opens it and clears this. */
  calOpen: { id: string; of: string } | null;
  openEvent(o: { id: string; of: string; start: number }): void;
  loadCalendars(): Promise<void>;
  openCalendar(at?: number | null): void;
  loadContacts(): Promise<void>;
  /** Someone in the address book with this address. */
  personOf(address: string): Person | null;
  /** Put a sender into these address books ("local" for this computer's), or show them if already there. */
  addToContacts(name: string, address: string, books?: string[]): Promise<void>;
  answerMcp: (id: number, allow: boolean, always: boolean) => Promise<void>;
  accountsFocus: string | null;
  /** The dialog open before this one (to go back to Settings). */
  dialogBack: Dialog;
  toast: { text: string; kind: "info" | "error"; id: number; action?: ToastAction } | null;
  /** The last mail export or import (running or finished). */
  transfer: TransferProgress | null;
  /** The message whose properties, headers or source are shown. */
  messageInfo: { id: number; tab: InfoTab } | null;

  init(): Promise<void>;
  t(key: Key, vars?: Record<string, string | number>): string;
  setView(v: View): void;
  setSearch(q: string): void;
  searchServer(): Promise<void>;
  reloadDrafts(): Promise<void>;
  loadNotes(): Promise<void>;
  /** The "Summaries" section, on one issue (default: the one shown last, else the newest). */
  showDigest(id?: number): void;
  pickNote(id: number): void;
  setUnreadOnly(v: boolean): void;
  loadList(): Promise<void>;
  reloadFolders(): Promise<void>;
  reloadAccounts(): Promise<void>;
  reloadOutbox(): Promise<void>;
  /** Accounts, settings or passwords changed underneath (other computer, other folder). */
  dataChanged(info: DataInfo): Promise<void>;
  select(id: number, mods?: { ctrl?: boolean; shift?: boolean }): void;
  moveSelection(delta: number): void;
  openMessage(id: number): Promise<void>;
  allowRemote(id: number): void;
  setSeen(seen: boolean, ids?: number[]): Promise<void>;
  /** Flag, or unflag when all of them already are; `value` says which. */
  toggleFlag(ids?: number[], value?: boolean): Promise<void>;
  archive(ids?: number[]): Promise<void>;
  trash(ids?: number[]): Promise<void>;
  spam(ids?: number[]): Promise<void>;
  openMessageInfo(id: number, tab: InfoTab): void;
  compose(
    mode: ComposeMode,
    opts?: { to?: string; messageId?: number; accountId?: string; prefill?: string },
  ): Promise<void>;
  refresh(): void;
  loadOlder(): Promise<void>;
  updateSettings(patch: Partial<Settings>): Promise<void>;
  toggleTheme(): void;
  openDialog(d: Dialog, focus?: string | null): void;
  toggleCollapsed(key: string): void;
  showToast(text: string, kind?: "info" | "error", action?: ToastAction): void;
}

/** One line about a finished mail export or import (and "open folder" after an export). */
export function transferSummary(
  p: TransferProgress,
  t: (key: Key, vars?: Record<string, string | number>) => string,
): { text: string; kind: "info" | "error"; action?: ToastAction } {
  if (p.state === "error") return { text: t("tr.failedJob", { error: p.error ?? "" }), kind: "error" };
  const parts = [
    t(p.state === "cancelled" ? "tr.cancelledJob" : p.kind === "export" ? "tr.exportedJob" : "tr.importedJob", {
      done: p.done,
    }),
  ];
  if (p.skipped) parts.push(t("tr.skippedSuffix", { n: p.skipped }));
  if (p.failed) parts.push(t("tr.failedSuffix", { n: p.failed }));
  const text = parts.join(" ");
  const action =
    p.kind === "export" && p.state === "done"
      ? { label: t("tr.openFolder"), run: () => void api.transferReveal() }
      : undefined;
  return { text, kind: p.failed > 0 ? "error" : "info", action };
}

const SEEN_KEY = "vistivka.notesSeen.v2";

function loadSeen(): number[] {
  try {
    const v = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "number") : [];
  } catch {
    return [];
  }
}

function saveSeen(ids: number[]) {
  localStorage.setItem(SEEN_KEY, JSON.stringify(ids));
}

function sameView(a: View, b: View): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

const media = window.matchMedia("(prefers-color-scheme: dark)");

function resolveTheme(s: Settings): "dark" | "light" {
  if (s.theme === "dark" || s.theme === "light") return s.theme;
  return media.matches ? "dark" : "light";
}

async function applyNativeTheme(s: Settings) {
  if (!isTauri) return;
  try {
    await getCurrentWindow().setTheme(s.theme === "system" ? null : s.theme);
  } catch {
    /* not supported on this platform */
  }
}

function loadCollapsed(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem("vistivka.collapsed") ?? "{}");
  } catch {
    return {};
  }
}

let listSeq = 0;
let openSeq = 0;
let toastSeq = 0;
let reloadTimer: ReturnType<typeof setTimeout> | undefined;
let pending = { folders: false, messages: false };

export const useStore = create<State>((set, get) => ({
  ready: false,
  platform: "windows",
  lang: resolveLang("auto"),
  theme: resolveTheme(DEFAULT_SETTINGS),
  settings: DEFAULT_SETTINGS,
  accounts: [],
  folders: [],
  status: {},

  view: { type: "allInbox" },
  search: "",
  server: null,
  waitingDrafts: [],
  unreadOnly: false,
  limit: PAGE,
  messages: [],
  listLoading: false,
  loadingOlder: false,

  selected: [],
  anchor: null,
  current: null,
  currentLoading: false,
  currentError: null,
  remoteAllowed: {},
  outbox: [],
  notes: [],
  noteSel: null,
  digestSel: null,
  notesSeen: loadSeen(),
  journal: false,
  journalPick: null,
  searchIn: loadSearchIn(),
  listedFor: "",
  digestBusy: [],
  data: null,
  labelCounts: {},
  async reloadLabels() {
    try {
      const l = await api.labelCounts();
      set({ labelCounts: Object.fromEntries(l.map((c) => [c.id, c])) });
    } catch {
      /* the counts stay as they were */
    }
  },
  aiTarget: null,
  openAiReply(id) {
    set({ aiTarget: id, dialog: "aiReply", dialogBack: get().dialog });
  },
  showMessage(id) {
    set({ dialog: null, selected: [id], anchor: id });
    void get().openMessage(id);
  },

  collapsed: loadCollapsed(),
  dialog: null,
  mcpAsks: [],
  update: null,
  module: "mail",
  contacts: null,
  contactFocus: null,
  createRequest: null,
  calendars: [],
  calTick: 0,
  calDate: null,
  calOpen: null,

  setModule(m, focus = null) {
    set({ module: m, contactFocus: focus });
    // The search changed while the mail was out of sight.
    if (m === "mail" && get().listedFor !== searchFor(get(), "mail")) void get().loadList();
    if (m === "contacts") void get().loadContacts();
    if (m === "calendar") void get().loadCalendars();
  },

  create(kind) {
    if (kind === "letter") return void get().compose("new");
    get().setModule(kind === "event" ? "calendar" : "contacts");
    set({ createRequest: kind });
  },

  async loadCalendars() {
    try {
      set({ calendars: await api.calendarList() });
    } catch (e) {
      get().showToast(e instanceof Error ? e.message : String(e), "error");
    }
  },

  openEvent(o) {
    set({ calDate: o.start, calOpen: { id: o.id, of: o.of } });
    get().setModule("calendar");
  },

  openCalendar(at = null) {
    set({ calDate: at });
    get().setModule("calendar");
  },

  async loadContacts() {
    try {
      set({ contacts: await api.contactsList() });
    } catch (e) {
      get().showToast(e instanceof Error ? e.message : String(e), "error");
    }
  },

  personOf(address) {
    const a = address.trim().toLowerCase();
    if (!a) return null;
    return get().contacts?.people.find((p) => p.emails.some((e) => e.value.toLowerCase() === a)) ?? null;
  },

  async addToContacts(name, address, books = ["local"]) {
    const known = get().personOf(address);
    if (known) return get().setModule("contacts", known.id);
    let p: Person | null = null;
    for (const book of books) {
      p = await api.contactSave({
        ...EMPTY_PERSON,
        book,
        name: name.trim() || address,
        emails: [{ value: address, label: "" }],
      });
    }
    await get().loadContacts();
    if (!p) return;
    get().showToast(get().t("ct.added", { name: p.name }), "info", {
      label: get().t("ct.open"),
      run: () => get().setModule("contacts", p.id),
    });
  },
  answerMcp: async (id, allow, always) => {
    set({ mcpAsks: get().mcpAsks.filter((a) => a.id !== id) });
    try {
      await api.mcpAnswer(id, allow, always);
    } catch (e) {
      get().showToast(e instanceof Error ? e.message : String(e), "error");
    }
  },
  accountsFocus: null,
  dialogBack: null,
  toast: null,
  transfer: null,
  messageInfo: null,

  t: (key, vars) => translate(get().lang, key, vars),

  async init() {
    const [platform, settings, accounts, folders, statuses] = await Promise.all([
      api.platform(),
      api.settingsGet(),
      api.accountsList(),
      api.foldersList(),
      api.syncStatus(),
    ]);
    const lang = resolveLang(settings.language);
    set({
      platform,
      settings,
      lang,
      theme: resolveTheme(settings),
      accounts,
      folders,
      status: Object.fromEntries(statuses.map((s) => [s.accountId, s])),
      ready: true,
    });
    void api.setUiLanguage(lang);
    void applyNativeTheme(settings);
    media.addEventListener("change", () => set({ theme: resolveTheme(get().settings) }));

    await on<{ folders: boolean; messages: boolean }>("data-changed", (p) => {
      pending.folders ||= p.folders;
      pending.messages ||= p.messages;
      clearTimeout(reloadTimer);
      reloadTimer = setTimeout(() => {
        const what = pending;
        pending = { folders: false, messages: false };
        if (what.folders) void get().reloadFolders();
        if (what.messages) void get().loadList();
        if (what.messages) void get().reloadLabels();
        void get().reloadAccounts();
      }, 250);
    });
    await on<{ queued: string | null; sent: string | null }>("outbox-changed", (p) => {
      void get().reloadOutbox();
      const subject = (s: string) => s || get().t("list.noSubject");
      if (p.queued != null) get().showToast(get().t("outbox.queued", { subject: subject(p.queued) }));
      if (p.sent != null) get().showToast(get().t("outbox.sent", { subject: subject(p.sent) }));
    });
    void get().reloadOutbox();
    await on("drafts-changed", () => void get().reloadDrafts());
    void get().reloadDrafts();
    await on<SyncStatus>("sync-status", (s) => set({ status: { ...get().status, [s.accountId]: s } }));
    await on<Settings>("settings-changed", (s) => {
      const lang = resolveLang(s.language);
      if (lang !== get().lang) void api.setUiLanguage(lang);
      set({ settings: s, theme: resolveTheme(s), lang });
    });
    await on<DataInfo>("store-changed", (info) => void get().dataChanged(info));
    void get().reloadLabels();
    // A daily summary is ready.
    void get().loadNotes();
    await on<Note>("ai-note", (n) => {
      void get().loadNotes();
      if (get().module === "digest" && !get().current) return get().pickNote(n.id);
      get().showToast(n.title, "info", { label: get().t("ai.open"), run: () => get().showDigest(n.id) });
    });
    // A compose window asked for a settings section (its templates, say).
    await on<string>("open-settings", (section) => get().openDialog("settings", section));
    await on<TransferProgress>("mail-transfer", (p) => {
      const was = get().transfer;
      set({ transfer: p });
      // Finished while its window was closed: say so.
      if (p.state !== "running" && was?.job === p.job && was.state === "running" && get().dialog !== "transfer") {
        const { text, kind, action } = transferSummary(p, get().t);
        get().showToast(text, kind, action);
      }
    });
    void api.transferStatus().then((p) => p && set({ transfer: p }));
    await on<McpAsk>("mcp-ask", (a) => set({ mcpAsks: [...get().mcpAsks.filter((x) => x.id !== a.id), a] }));
    await on<number>("mcp-ask-done", (id) => set({ mcpAsks: get().mcpAsks.filter((x) => x.id !== id) }));
    void api.mcpAsks().then((l) => l.length && set({ mcpAsks: l }));
    await on("contacts-changed", () => {
      if (get().contacts) void get().loadContacts();
    });
    void get().loadContacts();
    await on("calendar-changed", () => {
      set({ calTick: get().calTick + 1 });
      void get().loadCalendars();
    });
    void get().loadCalendars();
    await on<UpdateInfo>("update-available", (u) => {
      set({ update: u });
      // Installed by itself at a quiet moment: nothing to decide.
      if (get().settings.updateInstall === "auto") return;
      get().showToast(get().t("upd.toast", { version: u.version }), "info", {
        label: get().t("upd.show"),
        run: () => get().openDialog("settings", "updates"),
      });
    });
    await on<McpCall>("mcp-activity", (c) => {
      const changes = [
        "mark_messages",
        "move_messages",
        "delete_messages",
        "label_messages",
        "save_attachment",
        "send_message",
      ];
      if (c.error || !changes.includes(c.tool)) return;
      const t = get().t;
      const detail = mcpDetail(c, t);
      const what = `${t(`mcp.tool.${c.tool}` as Key)}${c.count != null ? ` (${c.count})` : ""}${detail ? ` — ${detail}` : ""}`;
      get().showToast(`${c.client}: ${what}`);
    });
    void api.dataInfo().then((info) => {
      set({ data: info });
      if (info.master === "locked" && !get().dialog) get().openDialog("unlock");
    });
    await get().loadList();
  },

  setView(v) {
    if (get().module !== "mail") set({ module: "mail" });
    if (sameView(v, get().view) && !get().search) return;
    set({ view: v, search: "", server: null, selected: [], anchor: null, current: null, limit: PAGE, messages: [] });
    void get().loadList();
    syncShown(get);
  },

  setSearch(q) {
    // Each part filters itself in place; the mail list only while it is in sight.
    const server = get().server;
    set({ search: q, server: server && server.query === q.trim() ? server : null });
    if (get().module === "mail") {
      set({ selected: [], anchor: null });
      void get().loadList();
    }
  },

  setSearchIn(kinds) {
    localStorage.setItem(SEARCH_IN_KEY, JSON.stringify(kinds));
    set({ searchIn: kinds });
    if (get().module === "mail" && get().listedFor !== searchFor(get(), "mail")) void get().loadList();
  },

  showJournal(line = null) {
    set({
      module: "digest",
      journal: true,
      journalPick: line,
      dialog: null,
      current: null,
      selected: [],
      anchor: null,
    });
  },

  async searchServer() {
    const query = get().search.trim();
    if (!query) return;
    set({ server: { query, busy: true, ids: [], truncated: false, failed: [], error: null } });
    try {
      const r = await api.searchServer(query);
      if (get().server?.query !== query) return;
      set({
        server: {
          query,
          busy: false,
          ids: r.messages.map((m) => m.id),
          truncated: r.truncated,
          failed: r.failed,
          error: null,
        },
      });
      await get().loadList();
    } catch (e) {
      if (get().server?.query === query)
        set({
          server: { query, busy: false, ids: [], truncated: false, failed: [], error: (e as Error).message },
        });
    }
  },

  async loadNotes() {
    try {
      const notes = await api.aiNotes("digest");
      const sel = get().noteSel;
      // The first time, what is there already is not new.
      if (localStorage.getItem(SEEN_KEY) == null) {
        saveSeen(notes.map((n) => n.id));
        set({ notesSeen: notes.map((n) => n.id) });
      }
      const ids = new Set(notes.map((n) => n.id));
      set({
        notes,
        notesSeen: get().notesSeen.filter((id) => ids.has(id)),
        noteSel: sel != null && ids.has(sel) ? sel : null,
      });
    } catch {
      /* the list stays as it was */
    }
  },

  showDigest(id) {
    if (get().module !== "digest") set({ module: "digest" });
    const pick = id ?? get().noteSel ?? get().notes[0]?.id;
    if (pick != null) get().pickNote(pick);
    else {
      const first = get().digestSel ?? get().settings.digests[0]?.id ?? null;
      set({ journal: false, digestSel: first, current: null, selected: [], anchor: null });
    }
  },

  pickDigest(id) {
    const newest = get().notes.find((n) => n.digestId === id);
    if (newest) return get().pickNote(newest.id);
    set({ digestSel: id, noteSel: null, journal: false, current: null, selected: [], anchor: null });
  },

  async makeDigest(id) {
    if (get().digestBusy.includes(id)) return;
    set({ digestBusy: [...get().digestBusy, id] });
    try {
      const n = await api.aiDigestNow(id);
      await get().loadNotes();
      if (get().module === "digest") get().pickNote(n.id);
    } catch (e) {
      get().showToast((e as Error).message ?? String(e), "error");
    } finally {
      set({ digestBusy: get().digestBusy.filter((x) => x !== id) });
    }
  },

  pickNote(id) {
    // A letter opened from a summary's link gives its place back to the summary.
    const digestSel = get().notes.find((n) => n.id === id)?.digestId ?? get().digestSel;
    set({ noteSel: id, digestSel, journal: false, current: null, selected: [], anchor: null });
    if (!get().notesSeen.includes(id)) {
      const seen = [...get().notesSeen, id];
      saveSeen(seen);
      set({ notesSeen: seen });
    }
  },

  async reloadDrafts() {
    try {
      set({ waitingDrafts: await api.draftsWaiting() });
    } catch {
      /* the list stays as it was */
    }
  },

  setUnreadOnly(v) {
    set({ unreadOnly: v });
  },

  async loadList() {
    const seq = ++listSeq;
    const { view, limit } = get();
    const search = searchFor(get(), "mail");
    set({ listLoading: true, listedFor: search });
    try {
      let messages = await api.messagesList({ view, search, limit });
      // What the server's search found and the local one does not (text, old mail).
      const server = get().server;
      if (search && server && server.query === search.trim() && server.ids.length) {
        const have = new Set(messages.map((m) => m.id));
        const more = server.ids.filter((id) => !have.has(id));
        if (more.length) {
          const found = await api.messagesByIds(more);
          messages = [...messages, ...found].sort((a, b) => b.date - a.date);
        }
      }
      if (seq !== listSeq) return;
      // Keep the open message's local "seen" state until the server catches up.
      const cur = get().current;
      if (cur) {
        const m = messages.find((x) => x.id === cur.id);
        if (m) m.seen = m.seen || cur.seen;
      }
      const ids = new Set(messages.map((m) => m.id));
      set({ messages, listLoading: false, selected: get().selected.filter((id) => ids.has(id)) });
    } catch (e) {
      if (seq === listSeq) set({ listLoading: false });
      get().showToast(String((e as Error).message), "error");
    }
  },

  async reloadFolders() {
    set({ folders: await api.foldersList() });
  },

  async reloadAccounts() {
    set({ accounts: await api.accountsList() });
  },

  async dataChanged(info) {
    set({ data: info });
    if (info.master === "locked" && !get().dialog) get().openDialog("unlock");
    if (info.master !== "locked" && get().dialog === "unlock") get().openDialog(null);
    const [accounts, folders, settings] = await Promise.all([api.accountsList(), api.foldersList(), api.settingsGet()]);
    const view = get().view;
    const gone = "accountId" in view && !accounts.some((a) => a.id === view.accountId);
    set({ accounts, folders, settings, theme: resolveTheme(settings) });
    if (gone) get().setView({ type: "allInbox" });
    else void get().loadList();
    void get().reloadOutbox();
  },

  async reloadOutbox() {
    try {
      set({ outbox: await api.outboxList() });
    } catch {
      /* the list stays as it was */
    }
  },

  select(id, mods = {}) {
    const { messages, selected, anchor } = get();
    if (mods.shift && anchor != null) {
      const a = messages.findIndex((m) => m.id === anchor);
      const b = messages.findIndex((m) => m.id === id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        set({ selected: messages.slice(lo, hi + 1).map((m) => m.id), current: null });
        return;
      }
    }
    if (mods.ctrl) {
      const next = selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id];
      set({ selected: next, anchor: id });
      if (next.length === 1) void get().openMessage(next[0]);
      else set({ current: null });
      return;
    }
    set({ selected: [id], anchor: id });
    void get().openMessage(id);
  },

  moveSelection(delta) {
    const { messages, selected } = get();
    if (!messages.length) return;
    const last = selected[selected.length - 1];
    let idx = messages.findIndex((m) => m.id === last);
    idx = idx < 0 ? 0 : Math.min(messages.length - 1, Math.max(0, idx + delta));
    get().select(messages[idx].id);
    document.querySelector(`[data-msg-id="${messages[idx].id}"]`)?.scrollIntoView({ block: "nearest" });
  },

  async openMessage(id) {
    const seq = ++openSeq;
    set({ currentLoading: true, currentError: null });
    set({ messages: get().messages.map((m) => (m.id === id && !m.seen ? { ...m, seen: true } : m)) });
    try {
      const msg = await api.messageGet(id);
      if (seq !== openSeq) return;
      set({ current: msg, currentLoading: false });
    } catch (e) {
      if (seq !== openSeq) return;
      set({ current: null, currentLoading: false, currentError: (e as Error).message });
    }
  },

  allowRemote(id) {
    set({ remoteAllowed: { ...get().remoteAllowed, [id]: true } });
  },

  async setSeen(seen, ids) {
    const target = ids ?? get().selected;
    if (!target.length) return;
    set({ messages: get().messages.map((m) => (target.includes(m.id) ? { ...m, seen } : m)) });
    try {
      await api.setSeen(target, seen);
    } catch (e) {
      get().showToast((e as Error).message, "error");
    }
  },

  async toggleFlag(ids, value) {
    const target = ids ?? get().selected;
    if (!target.length) return;
    const msgs = get().messages.filter((m) => target.includes(m.id));
    const flagged = value ?? !(msgs.length > 0 && msgs.every((m) => m.flagged));
    set({
      messages: get().messages.map((m) => (target.includes(m.id) ? { ...m, flagged } : m)),
      current: get().current && target.includes(get().current!.id) ? { ...get().current!, flagged } : get().current,
    });
    try {
      await api.setFlagged(target, flagged);
    } catch (e) {
      get().showToast((e as Error).message, "error");
    }
  },

  archive: (ids) => removeSelected(get, set, api.archive, ids),
  trash: (ids) => removeSelected(get, set, api.trash, ids),
  spam: (ids) => removeSelected(get, set, api.spam, ids),

  openMessageInfo(id, tab) {
    set({ dialog: "message", messageInfo: { id, tab } });
  },

  async compose(mode, opts = {}) {
    const messageId = opts.messageId ?? (mode === "new" ? undefined : (get().current?.id ?? get().selected[0]));
    if (mode !== "new" && messageId == null) return;
    try {
      await api.composeOpen({ mode, messageId, to: opts.to, accountId: opts.accountId, prefill: opts.prefill });
    } catch (e) {
      get().showToast((e as Error).message, "error");
    }
  },

  refresh() {
    void api.syncAll();
    syncShown(get);
    // The button sits above every pane, so it also brings calendars and address books up to date. Their own
    // panes show a server's errors; here a failed check just leaves what is there.
    void api
      .calendarSync(null)
      .then((calendars) => set({ calendars }))
      .catch(() => {});
    void api
      .contactsSync(null)
      .then((contacts) => set({ contacts }))
      .catch(() => {});
  },

  async loadOlder() {
    const v = get().view;
    set({ loadingOlder: true, limit: get().limit + 200 });
    try {
      if (v.type === "folder") await api.loadOlder(v.accountId, v.path);
      await get().loadList();
    } catch (e) {
      get().showToast((e as Error).message, "error");
    } finally {
      set({ loadingOlder: false });
    }
  },

  async updateSettings(patch) {
    const settings = { ...get().settings, ...patch };
    const lang = resolveLang(settings.language);
    set({ settings, theme: resolveTheme(settings), lang });
    void applyNativeTheme(settings);
    if (patch.language) void api.setUiLanguage(lang);
    try {
      await api.settingsSet(settings);
    } catch (e) {
      get().showToast((e as Error).message, "error");
    }
  },

  toggleTheme() {
    void get().updateSettings({ theme: get().theme === "dark" ? "light" : "dark" });
  },

  openDialog(dialog, focus = null) {
    set({ dialog, accountsFocus: focus, dialogBack: get().dialog });
  },

  toggleCollapsed(key) {
    const collapsed = { ...get().collapsed, [key]: !get().collapsed[key] };
    localStorage.setItem("vistivka.collapsed", JSON.stringify(collapsed));
    set({ collapsed });
  },

  showToast(text, kind = "info", action) {
    const id = ++toastSeq;
    set({ toast: { text, kind, id, action } });
    setTimeout(
      () => {
        if (get().toast?.id === id) set({ toast: null });
      },
      kind === "error" || action ? 7000 : 3500,
    );
  },
}));

/** Check the folders behind the view on the server. "Spam" in Favorites is
 * every account's spam folder: mail moved there (by hand or by the block
 * list) would not show otherwise. */
function syncShown(get: () => State) {
  const v = get().view;
  if (v.type === "folder") void api.syncFolder(v.accountId, v.path);
  if (v.type === "junk") {
    const on = new Set(
      get()
        .accounts.filter((a) => a.enabled)
        .map((a) => a.id),
    );
    for (const f of get().folders)
      if (f.role === "junk" && on.has(f.accountId)) void api.syncFolder(f.accountId, f.path);
  }
}

/** Optimistically drop messages from the list, select the next one, then call the server. */
async function removeSelected(
  get: () => State,
  set: (p: Partial<State>) => void,
  action: (ids: number[]) => Promise<void>,
  ids?: number[],
) {
  const target = ids ?? get().selected;
  if (!target.length) return;
  const { messages, selected } = get();
  if (ids && !ids.some((id) => selected.includes(id))) {
    // Acting on a row that is not selected: keep the current selection.
    set({ messages: messages.filter((m) => !ids.includes(m.id)) });
    try {
      await action(ids);
    } catch (e) {
      get().showToast((e as Error).message, "error");
      void get().loadList();
    }
    return;
  }
  const lastIdx = Math.max(...target.map((id) => messages.findIndex((m) => m.id === id)));
  const remaining = messages.filter((m) => !target.includes(m.id));
  const next = remaining[Math.min(lastIdx - target.length + 1, remaining.length - 1)] ?? null;
  set({ messages: remaining, selected: next ? [next.id] : [], anchor: next?.id ?? null, current: null });
  if (next) void get().openMessage(next.id);
  try {
    await action(target);
  } catch (e) {
    get().showToast((e as Error).message, "error");
    void get().loadList();
  }
}

/** Translation hook bound to the current language. */
export function useT() {
  const lang = useStore((s) => s.lang);
  return (key: Key, vars?: Record<string, string | number>) => translate(lang, key, vars);
}
