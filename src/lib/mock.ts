// In-memory demo backend used when the UI runs in a plain browser
// (`npm run dev` without Tauri). All data is fictional.
import type {
  Note,
  LogEntry,
  LogQuery,
  Person,
  AddressBook,
  AiConnection,
  Account,
  ComposeInit,
  DataInfo,
  Folder,
  ForeignAccount,
  ListRequest,
  MessageFull,
  MessageSummary,
  OutboxItem,
  Settings,
  TransferProgress,
} from "./types";
import { MCP_ALL, MCP_READ } from "./types";
import { calendarCommand } from "./mockCalendar";
import { pgpCommand } from "./mockPgp";

type Listener = (payload: unknown) => void;
const listeners = new Map<string, Set<Listener>>();

function emit(event: string, payload: unknown) {
  listeners.get(event)?.forEach((l) => l(payload));
}

export async function listen(event: string, cb: Listener) {
  if (!listeners.has(event)) listeners.set(event, new Set());
  listeners.get(event)!.add(cb);
  return () => listeners.get(event)!.delete(cb);
}

const srv = (host: string, port: number) => ({ host, port, security: "ssl" as const, username: "" });

const accounts: Account[] = [
  {
    id: "a1",
    email: "olena@example.com",
    name: "olena@example.com",
    displayName: "Олена Демо",
    color: "#3b82f6",
    imap: srv("imap.gmail.com", 993),
    smtp: srv("smtp.gmail.com", 465),
    signature: "З повагою,\nОлена",
    saveSent: true,
    enabled: true,
    isDefault: true,
    oauth: "google",
    trustedSenders: [],
  },
  {
    id: "a2",
    email: "work@example.org",
    name: "Робота",
    displayName: "Олена Демо",
    color: "#f97316",
    imap: srv("imap.ukr.net", 993),
    smtp: srv("smtp.ukr.net", 465),
    signature: "",
    saveSent: true,
    enabled: true,
    isDefault: false,
    oauth: null,
    trustedSenders: [],
  },
  {
    id: "a3",
    email: "projects@example.com",
    name: "projects@example.com",
    displayName: "Olena",
    color: "#22c55e",
    imap: srv("imap.gmail.com", 993),
    smtp: srv("smtp.gmail.com", 465),
    signature: "",
    saveSent: true,
    enabled: true,
    isDefault: false,
    oauth: null,
    trustedSenders: [],
  },
];

const roles: [string, string | null][] = [
  ["INBOX", "inbox"],
  ["[Gmail]/Sent Mail", "sent"],
  ["[Gmail]/Drafts", "drafts"],
  ["[Gmail]/Spam", "junk"],
  ["[Gmail]/Trash", "trash"],
  ["[Gmail]/All Mail", "all"],
  ["Подорожі", null],
  ["Рахунки", null],
];

const folders: Folder[] = accounts.flatMap((a) =>
  roles.map(([path, role]) => ({
    accountId: a.id,
    path,
    name: path.split("/").pop()!,
    role: role as Folder["role"],
    selectable: true,
    unseen: 0,
    total: 0,
    depth: 0,
  })),
);

const senders = [
  ["Rust Weekly", "news@rustweekly.example"],
  ["Максим Коваль", "maksym@example.com"],
  ["Служба доставки «Швидко»", "info@shvydko.example"],
  ["Банк «Світанок»", "noreply@svitanok.example"],
  ["Ірина Бондар", "iryna.bondar@example.org"],
  ["Книжковий клуб", "club@books.example"],
  ["GitHub", "notifications@github.example"],
  ["Андрій Мельник", "andriy@example.net"],
  ["Medium Digest", "digest@medium.example"],
  ["Tauri Team", "hello@tauri.example"],
  ["Мовний тренер", "hello@lingvo.example"],
  ["Аня Шевчук", "anya@example.com"],
];
const subjects = [
  [
    "Підсумки тижня: async у стабільному Rust",
    "Цього тижня — нові можливості async closures, огляд крейтів і вакансії.",
  ],
  ["Зустріч у четвер о 15:00", "Привіт! Пропоную перенести зустріч на четвер, бо в середу я на конференції."],
  [
    "Ваше відправлення прибуло у відділення №12",
    "Посилка 20450012345678 чекає на вас. Термін безкоштовного зберігання — 5 днів.",
  ],
  ["Виписка за листопад", "Шановний клієнте, виписка за вашим рахунком за листопад у вкладенні."],
  ["Фото з походу в Карпати 🏔", "Нарешті розібрала фото! Найкращі — у вкладенні, решта в альбомі."],
  [
    "Нова книга місяця: «Сто років самотності»",
    "Обговорення книги місяця відбудеться в суботу. Реєструйтесь заздалегідь.",
  ],
  ["[vistivka] PR #42: add IMAP IDLE support", "andriy-m requested your review on this pull request."],
  ["Re: Договір на розробку", "Переглянув правки, все ок. Можемо підписувати в понеділок."],
  [
    "Please Don't Start Over: Durable Execution for Workflows",
    "Your analysis has finished on the cluster, but the workflow failed at step 7...",
  ],
  ["Tauri 2.13 released", "Highlights: faster startup, smaller bundles, and improved window APIs."],
  ["Час для уроку! 🔥 Не переривайте серію", "Ви на серії 128 днів. П'ять хвилин сьогодні — і рекорд збережено!"],
  ["Квитки на концерт", "Купила нам квитки на суботу 🎶 Вхід о 19:00, не запізнюйся!"],
];

let nextId = 1;
const now = Date.now();
const H = 3_600_000;
const messages: (MessageSummary & { html: string })[] = [];
const offsets = [0.3, 1.5, 3, 6, 20, 26, 30, 47, 52, 70, 95, 120, 150, 170, 200, 260, 330, 400, 500, 700, 900, 1200];
for (let i = 0; i < 54; i++) {
  const acc = accounts[i % 3];
  const k = (i * 5) % subjects.length;
  const [name, address] = senders[k];
  const [subject, preview] = subjects[k];
  const folder =
    i % 11 === 10 ? "[Gmail]/Sent Mail" : i % 13 === 12 ? "Рахунки" : i % 17 === 16 ? "[Gmail]/Spam" : "INBOX";
  messages.push({
    id: nextId++,
    accountId: acc.id,
    folder,
    uid: 1000 - i,
    subject,
    from: folder.includes("Sent") ? { name: acc.displayName, address: acc.email } : { name, address },
    to: folder.includes("Sent") ? [{ name, address }] : [{ name: acc.displayName, address: acc.email }],
    date: now - (offsets[i % offsets.length] + Math.floor(i / offsets.length) * 1500) * H,
    seen: i % 4 !== 0,
    flagged: i % 9 === 3,
    answered: false,
    hasAttachments: i % 5 === 3,
    preview,
    labels: i % 7 === 2 ? ["lw"] : i % 8 === 5 ? ["lb", "lw"] : [],
    html: `<div style="max-width:600px;margin:auto;font-family:Georgia,serif">
      <h2 style="color:#1d4ed8">${subject}</h2>
      <p>${preview}</p>
      <p>Lorem ipsum dolor sit amet, consectetur adipiscing elit. Integer posuere erat a ante venenatis dapibus.</p>
      ${i % 3 === 0 ? '<p><img src="https://tracker.example/pixel.gif" width="1" height="1"></p>' : ""}
      <p><a href="https://tauri.app">Відкрити в браузері</a></p></div>`,
  });
}

const secrets = new Set<string>();
let autostart = { on: false, hidden: false };
let mcpToken = "lst_demoKeyForTheBrowserPreview0123456789abc";
const person = (p: Partial<Person>): Person => ({
  id: crypto.randomUUID(),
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
  updated: Date.now(),
  uid: "",
  href: "",
  etag: "",
  dirty: false,
  ...p,
});
const books: AddressBook[] = [
  {
    id: "dav1",
    name: "Nextcloud",
    url: "https://cloud.example/remote.php/dav/addressbooks/users/olena/contacts/",
    user: "olena",
    account: null,
    synced: Date.now() - 6 * 60_000,
    error: null,
    readOnly: false,
  },
  {
    // Google names every mailbox's address book alike: the picker tells them apart by the mailbox.
    id: "dav2",
    name: "Address book",
    url: "https://www.googleapis.com/carddav/v1/principals/olena@example.com/lists/default/",
    user: "olena@example.com",
    account: "a1",
    synced: Date.now() - 4 * 60_000,
    error: null,
    readOnly: false,
  },
];
let people: Person[] = [
  person({
    name: "Ірина Бондар",
    first: "Ірина",
    last: "Бондар",
    emails: [
      { value: "iryna.bondar@example.org", label: "work" },
      { value: "iryna.b@home.example", label: "home" },
    ],
    phones: [{ value: "+380 67 123 45 67", label: "mobile" }],
    org: "Світанок",
    title: "Продакт-менеджерка",
    birthday: "1990-04-12",
    address: "вул. Сагайдачного, 5\n04070 Київ",
    note: "Познайомились на конференції у 2024-му.",
  }),
  person({
    name: "Андрій Мельник",
    first: "Андрій",
    last: "Мельник",
    emails: [{ value: "andriy@example.net", label: "" }],
    phones: [{ value: "+380 50 765 43 21", label: "work" }],
    book: "dav1",
    href: "/remote.php/dav/addressbooks/users/olena/contacts/a1.vcf",
  }),
  person({
    name: "Аня Шевчук",
    first: "Аня",
    last: "Шевчук",
    emails: [{ value: "anya@example.com", label: "" }],
    book: "dav1",
  }),
  person({
    name: "Tauri Team",
    org: "Tauri",
    emails: [{ value: "hello@tauri.example", label: "work" }],
    url: "tauri.app",
  }),
];
let mcpGrants = [{ id: "g1", name: "Claude Code", created: Date.now() - 86400_000 * 3, used: Date.now() - 3600_000 }];
const mcpClients = [
  {
    key: "desktop",
    name: "Claude Desktop",
    installed: true,
    connected: false,
    path: String.raw`C:\Users\demo\AppData\Roaming\Claude\claude_desktop_config.json`,
  },
  {
    key: "cursor",
    name: "Cursor",
    installed: false,
    connected: false,
    path: String.raw`C:\Users\demo\.cursor\mcp.json`,
  },
];
/** ?ask=connect|label|save|send shows that confirmation in the preview. */
function demoAsks() {
  const kind = new URLSearchParams(location.search).get("ask");
  if (!kind) return [];
  const base = {
    id: 1,
    client: "Claude Desktop",
    messages: ["Виписка за листопад — Monobank", "Рахунок №118 — ТОВ «Сонце»"],
    count: 2,
    read: null,
    flagged: null,
    target: null,
    label: null,
    on: null,
    from: null,
    to: null,
    cc: null,
    bcc: null,
    subject: null,
    body: null,
    expires: Date.now() + 120_000,
  };
  switch (kind) {
    case "connect":
      return [
        {
          ...base,
          tool: "connect",
          client: "Claude Code",
          target: "http://localhost:53682/callback",
          messages: [],
          count: 0,
        },
      ];
    case "label":
      return [{ ...base, tool: "label_messages", label: "Фінанси", on: true }];
    case "save":
      return [
        {
          ...base,
          tool: "save_attachment",
          target: String.raw`C:\Users\demo\Downloads\Vistivka`,
          messages: ["vypyska-11-2026.pdf", "rakhunok-118.xlsx"],
        },
      ];
    default:
      return [
        {
          ...base,
          tool: "send_message",
          from: "Олег <oleg@example.com>",
          to: "Олена <olena@example.com>",
          subject: "Re: Зустріч у четвер",
          body: "Добре, у четвер о 10:00 підходить.",
        },
      ];
  }
}
let transfer: TransferProgress | null = null;
let transferTimer: ReturnType<typeof setInterval> | undefined;
const tbAccounts = (): ForeignAccount[] =>
  [
    { email: "olena@example.com", name: "Gmail", host: "imap.gmail.com", smtp: "smtp.gmail.com", oauth: "google" },
    { email: "olena@example.net", name: "ukr.net", host: "imap.ukr.net", smtp: "smtp.ukr.net", oauth: null },
    {
      email: "olena@old-provider.example",
      name: "Старий POP3",
      host: "pop.old-provider.example",
      smtp: "",
      oauth: null,
    },
  ].map((a, i) => ({
    key: `default/account${i + 1}`,
    source: "Thunderbird",
    profile: "default-release",
    email: a.email,
    name: a.name,
    displayName: "Олена Коваль",
    imap: { host: a.host, port: 993, security: "ssl", username: a.email },
    smtp: { host: a.smtp, port: 465, security: "ssl", username: a.email },
    oauth: a.oauth,
    signature: "",
    exists: accounts.some((x) => x.email === a.email),
    problem: a.host.startsWith("pop.") ? "pop3" : null,
  }));
/** A pretend transfer that moves along on a timer. */
function runTransfer(kind: "export" | "import", accountId: string, total: number, extra: Partial<TransferProgress>) {
  clearInterval(transferTimer);
  transfer = {
    job: `j${Date.now()}`,
    kind,
    state: "running",
    accountId,
    current: "",
    done: 0,
    skipped: 0,
    failed: 0,
    total,
    bytes: 0,
    totalBytes: total * 42_000,
    error: null,
    path: null,
    folder: null,
    ...extra,
  };
  emit("mail-transfer", { ...transfer });
  let tick = 0;
  transferTimer = setInterval(() => {
    const t = transfer!;
    if (t.state !== "running") return clearInterval(transferTimer);
    const step = Math.min(7, t.total - t.done - t.skipped);
    tick += 1;
    if (kind === "import" && tick % 5 === 0) t.skipped += 1;
    else t.done += step;
    t.bytes = Math.round(((t.done + t.skipped) / t.total) * t.totalBytes);
    if (t.done + t.skipped >= t.total) t.state = "done";
    emit("mail-transfer", { ...t });
  }, 120);
  return transfer.job;
}
const relay: Record<string, { lastOk: number | null; lastError: string | null; errorAt: number | null }> = {};

let settings: Settings = {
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
  googleClientId: "demo.apps.googleusercontent.com",
  googleClientSecret: "",
  pushMail: true,
  trayAnimation: true,
  blockedSenders: [],
  desktopScope: null,
  channels: [
    {
      id: "ch1",
      kind: "telegram",
      name: "Telegram",
      enabled: true,
      target: "123456789",
      server: "",
      topic: "",
      template: "",
      scope: {},
      ai: "*",
      aiPrompt: "",
    },
  ],
  ai: [
    {
      id: "ai1",
      name: "Claude",
      api: "anthropic",
      url: "https://api.anthropic.com",
      model: "claude-opus-5-5",
    },
    {
      id: "ai2",
      name: "Ollama",
      api: "openai",
      url: "http://localhost:11434/v1",
      model: "llama4",
    },
  ],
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
  templates: [
    {
      id: "tpl1",
      name: "Thanks, received",
      subject: "Re: documents",
      html: "<p>Hello, {toFirst}!</p><p>Thank you, I have received everything. I will reply in detail by Friday.</p><p>{me}</p>",
    },
  ],
  offlineDays: 0,
  labels: [
    { id: "lw", name: "Робота", color: "#3b82f6" },
    { id: "lb", name: "Рахунки", color: "#f97316" },
  ],
  aiScope: {},
  aiRules: [
    {
      id: "r1",
      name: "Реклама в архів",
      enabled: true,
      ai: "",
      scope: {},
      question: "Це реклама чи розсилка — чи особистий або діловий лист? Відповідай «реклама» або «лист».",
      outcomes: [
        { answer: "реклама", label: "", folder: "archive", read: true, flag: false, notify: false, channel: "" },
        { answer: "*", label: "lw", folder: "", read: false, flag: false, notify: false, channel: "" },
      ],
    },
  ],
  digests: [
    {
      id: "d0",
      name: "Ранкова",
      enabled: true,
      time: "09:00",
      every: 0,
      until: "18:00",
      days: [1, 2, 3, 4, 5, 6, 7],
      ai: "",
      scope: {},
      desktop: true,
      channels: [],
      prompt: "",
    },
    {
      id: "d1",
      name: "Рахунки",
      enabled: true,
      time: "08:00",
      every: 15,
      until: "15:00",
      days: [1, 2, 3, 4, 5],
      ai: "",
      scope: {},
      desktop: false,
      channels: ["ch1"],
      prompt: "Лише рахунки, оплати й банк.",
    },
  ],
  updateCheck: "daily",
  updateInstall: "ask",
};
let updateChecked: number | null = Date.now() - 5 * 3600_000;
const notes: Note[] = [
  {
    id: 1,
    kind: "digest",
    created: now - 5 * H,
    title: "Зведення пошти · сьогодні",
    text: `Потребує відповіді
- Олена Коваль просить підтвердити зустріч у четвер о 15:00 [#1]
- Директор чекає звіт за листопад до п'ятниці [#2]

Важливо
- Банк повідомляє про нові тарифи з 1 січня [#3]

Решта: 4 розсилки, 2 сповіщення сервісів.`,
    refs: [1, 2, 3],
    digestId: "d0",
  },
  {
    id: 2,
    kind: "digest",
    created: now - 29 * H,
    title: "Ранкова · вчора",
    text: `Потребує відповіді
- Максим Коваль пропонує перенести зустріч на четвер [#2]

Решта: 3 розсилки.`,
    refs: [2],
    digestId: "d0",
  },
  {
    id: 3,
    kind: "digest",
    created: now - 20 * H,
    title: "Рахунки · вчора",
    text: `Рахунки
- Банк «Світанок»: виписка за листопад, нові тарифи з 1 січня [#3]

Оплатити до 20 грудня: рахунок за хостинг.`,
    refs: [3],
    digestId: "d1",
  },
];
/** What the demo AI answers: about the open letter, or about all mail. */
/** The demo's AI journal: made on first use from the demo letters, so its lines open real ones. */
const journalLines: LogEntry[] = [];
const journalLetter = new Map<number, number>();
let journalCleared = false;
function journal(): LogEntry[] {
  if (journalLines.length || journalCleared) return journalLines;
  const inbox = messages.filter((m) => m.folder === "INBOX");
  const line = (
    i: number,
    m: (typeof messages)[number],
    e: Partial<LogEntry> & Pick<LogEntry, "by" | "who" | "whoName" | "actions">,
  ) => {
    const id = 100 + i;
    journalLetter.set(id, m.id);
    journalLines.push({
      id,
      at: now - (i * 47 + 12) * 60_000,
      ai: "",
      accountId: m.accountId,
      folder: m.folder,
      from: m.from.name || m.from.address,
      subject: m.subject,
      answer: "",
      error: null,
      undone: false,
      ...e,
    });
  };
  const rule = { by: "rule" as const, who: "r1", whoName: "Реклама в архів", ai: "Claude" };
  line(0, inbox[0], { ...rule, answer: "лист", actions: ["label:lw"] });
  line(1, inbox[1], { ...rule, answer: "реклама", actions: ["read", "move:Archive"] });
  line(2, inbox[2], { ...rule, answer: "лист", actions: ["label:lw"] });
  line(3, inbox[3], { by: "mcp", who: "Claude Desktop", whoName: "Claude Desktop", actions: ["flag"] });
  line(4, inbox[4], { ...rule, answer: "", actions: [], error: "Claude: перевищено ліміт запитів, спробуйте пізніше" });
  line(5, inbox[5], { by: "mcp", who: "Claude Desktop", whoName: "Claude Desktop", actions: ["trash:[Gmail]/Trash"] });
  line(30, inbox[6], { ...rule, answer: "реклама", actions: ["read", "move:Archive"], undone: true });
  line(40, inbox[7], { by: "mcp", who: "Cursor", whoName: "Cursor", actions: ["read"] });
  return journalLines;
}

async function askDemo(messageId: unknown) {
  await new Promise((r) => setTimeout(r, 1200));
  const about = messages.find((m) => m.id === messageId);
  if (about)
    return {
      text: `Олена просить підтвердити зустріч у четвер о 15:00 [#${about.id}].

- До зустрічі треба переглянути **document.pdf**: там договір на 3 сторінки, оплата до 20 грудня.
- Минулого разу ви домовлялися про те саме по телефону.

Можна відповісти коротко: підтвердити час і попросити порядок денний.`,
      messages: [strip(about)],
      searched: "",
    };
  const found = messages.slice(0, 4).map(strip);
  return {
    text: `Найближча зустріч з Оленою — у четвер о 15:00 [#${found[0].id}]. Вона також просила надіслати звіт [#${found[1].id}].`,
    messages: found,
    searched: "Олена, зустріч",
  };
}

/** The kept AI chats, each with its place: a letter, a mailbox or all mail. */
interface DemoChat {
  id: string;
  place: string;
  updated: number;
  turns: { question: string; answer: string; messages: unknown[]; searched: string }[];
}
const placeKey = (p: unknown) => {
  const { messageId, accountId } = (p ?? {}) as { messageId?: number | null; accountId?: string | null };
  return messageId != null ? `m:${messageId}` : accountId ? `a:${accountId}` : "all";
};
const chats: DemoChat[] = [
  {
    id: "demo1",
    place: "all",
    updated: Date.now() - 26 * 3600_000,
    turns: [
      {
        question: "Що писав банк цього місяця?",
        answer: "Банк надіслав виписку за листопад і нагадав про оплату картки до 20 грудня.",
        messages: [],
        searched: "банк, виписка",
      },
    ],
  },
];

function recount() {
  for (const f of folders) {
    const ms = messages.filter((m) => m.accountId === f.accountId && m.folder === f.path);
    f.total = ms.length;
    f.unseen = ms.filter((m) => !m.seen).length;
  }
}
recount();

const strip = ({ html: _h, ...m }: MessageSummary & { html: string }): MessageSummary => ({ ...m });

function changed() {
  recount();
  emit("data-changed", { accountId: null, folders: true, messages: true });
}

function roleOf(accountId: string, path: string) {
  return folders.find((f) => f.accountId === accountId && f.path === path)?.role;
}

function list(req: ListRequest): MessageSummary[] {
  const q = req.search.trim().toLowerCase();
  let r = messages.filter((m) => {
    const role = roleOf(m.accountId, m.folder);
    if (q) return [m.subject, m.from.name, m.from.address, m.preview].some((s) => s.toLowerCase().includes(q));
    switch (req.view.type) {
      case "allInbox":
        return role === "inbox";
      case "unread":
        return !m.seen && !["trash", "junk", "sent", "drafts", "all"].includes(role ?? "");
      case "flagged":
        return m.flagged && role !== "trash";
      case "junk":
        return role === "junk";
      case "outbox":
        return false;
      case "folder":
        return m.accountId === req.view.accountId && m.folder === req.view.path;
      case "label":
        return m.labels.includes(req.view.id) && role !== "trash";
    }
  });
  r = r.sort((a, b) => b.date - a.date).slice(0, req.limit);
  return r.map(strip);
}

function move(ids: number[], role: string) {
  for (const m of messages.filter((x) => ids.includes(x.id))) {
    const target = folders.find((f) => f.accountId === m.accountId && f.role === role);
    if (target) m.folder = target.path;
  }
  changed();
}

let outbox: OutboxItem[] = [
  {
    id: 1,
    accountId: accounts[1].id,
    subject: "Звіт за листопад",
    to: "director@company.example",
    created: now - 25 * 60000,
    attempts: 4,
    error: "SMTP: Connection error: no route to host",
    failed: false,
  },
];

let data: DataInfo = {
  dir: String.raw`C:\Users\demo\AppData\Roaming\io.github.vistivka.Vistivka`,
  isDefault: true,
  // ?locked: start as a computer that has not had the master password yet.
  master: new URLSearchParams(location.search).has("locked") ? "locked" : "none",
  mailDir: String.raw`C:\Users\demo\AppData\Roaming\io.github.vistivka.Vistivka\mail`,
  mailSize: 48_234_496,
  mailLocal: new URLSearchParams(location.search).has("busy"),
  mailBusyBy: new URLSearchParams(location.search).has("busy") ? "LAPTOP-7" : null,
};

const delay = (ms = 60) => new Promise((r) => setTimeout(r, ms));

/** Google mailboxes signed in again (in Accounts) with calendars and contacts allowed. */
const davGranted = new Set<string>();

/** A Google mailbox's calendars or contacts, as Google would list them; undefined for other mailboxes. */
async function googleDav(cmd: string, args: Record<string, any>) {
  const acc = accounts.find((a) => a.id === args.account);
  if (acc?.oauth !== "google" || !["caldav_discover", "carddav_discover"].includes(cmd)) return undefined;
  await delay(700);
  // Demo: the first sign-in asked for mail only.
  if (!davGranted.has(acc.id)) throw new Error("REAUTH: OAUTH_SCOPE_DAV");
  const base = `https://apidata.googleusercontent.com/caldav/v2/`;
  return cmd === "caldav_discover"
    ? [
        { url: `${base}${acc.email}/events/`, name: acc.email, readOnly: false, color: "#039be5" },
        { url: `${base}family/events/`, name: "Сім'я", readOnly: false, color: "#7cb342" },
        { url: `${base}uk.ukrainian%23holiday/events/`, name: "Свята в Україні", readOnly: true, color: "#0b8043" },
      ]
    : [
        {
          url: `https://www.googleapis.com/carddav/v1/principals/${acc.email}/lists/default/`,
          name: "Address Book",
          readOnly: false,
        },
      ];
}

export async function invoke(cmd: string, args: Record<string, any> = {}): Promise<unknown> {
  await delay();
  const fromGoogle = await googleDav(cmd, args);
  if (fromGoogle !== undefined) return fromGoogle;
  const fromCalendar = calendarCommand(cmd, args, emit);
  if (fromCalendar !== undefined) return fromCalendar;
  const fromPgp = pgpCommand(cmd, args, emit);
  if (fromPgp !== undefined) return fromPgp;
  switch (cmd) {
    case "platform":
      return "windows";
    case "set_ui_language":
    case "sync_status":
      return cmd === "sync_status" ? [] : null;
    case "settings_get":
      return settings;
    case "data_info":
      return data;
    case "data_open":
      return null;
    case "data_choose":
      return { dir: String.raw`D:\Dropbox\Vistivka`, accounts: null, same: false };
    case "data_use":
      data = { ...data, dir: args.dir, isDefault: false };
      emit("store-changed", data);
      return data;
    case "master_set":
      await delay(500);
      data = { ...data, master: "set" };
      return data;
    case "master_unlock":
      await delay(500);
      if (args.password !== "vistivka1") return false;
      data = { ...data, master: "set" };
      emit("store-changed", data);
      return true;
    case "master_reset":
      data = { ...data, master: "none" };
      emit("store-changed", data);
      return data;
    case "ai_reply":
      await new Promise((r) => setTimeout(r, 900));
      return "<p>Добрий день!</p><p>Дякую за лист. Четвер о 15:00 мені підходить, до зустрічі.</p>";
    case "ai_write":
      await new Promise((r) => setTimeout(r, 700));
      return args.selection
        ? `<p>${String(args.selection).trim()} (перероблено)</p>`
        : "<p>Постачання очікуємо до 20 грудня; якщо терміни зміняться, я одразу повідомлю.</p>";
    case "ai_ask": {
      const place = args.place as { messageId: number | null };
      const answer = await askDemo(place.messageId);
      let c = chats.find((x) => x.id === args.chat);
      if (!c) chats.push((c = { id: String(args.chat), place: placeKey(place), updated: 0, turns: [] }));
      c.updated = Date.now();
      c.turns.push({
        question: args.question,
        answer: answer.text,
        messages: answer.messages,
        searched: answer.searched,
      });
      return answer;
    }
    case "ai_notes":
      return notes.filter((n) => n.kind === args.kind);
    case "ai_digest_now": {
      await new Promise((r) => setTimeout(r, 1200));
      const like = notes.find((n) => n.digestId === args.id) ?? notes[0];
      const n = { ...like, id: Math.max(0, ...notes.map((x) => x.id)) + 1, created: Date.now(), digestId: args.id };
      notes.unshift(n);
      emit("ai-note", n);
      return n;
    }
    case "ai_notes_drop":
      notes.splice(0, notes.length, ...notes.filter((n) => n.digestId !== args.digestId));
      return null;
    case "ai_chats":
      return chats
        .filter((c) => c.place === placeKey(args.place))
        .sort((a, b) => b.updated - a.updated)
        .map((c) => ({ id: c.id, title: c.turns[0]?.question ?? "", updated: c.updated }));
    case "ai_chat":
      return chats.find((c) => c.id === args.chat && c.place === placeKey(args.place))?.turns ?? [];
    case "ai_chat_drop":
      chats.splice(0, chats.length, ...chats.filter((c) => c.id !== args.chat));
      return null;
    case "ai_log_list": {
      const q = args.query as LogQuery;
      const words = (q.search ?? "").toLowerCase().split(/\s+/).filter(Boolean);
      return journal()
        .filter((e) => (q.before == null || e.at < q.before) && (!q.who || e.who === q.who) && (!q.errors || e.error))
        .filter((e) => {
          const text = [e.subject, e.from, e.whoName, e.answer, e.ai, e.folder, ...e.actions, e.error ?? ""]
            .join(" ")
            .toLowerCase();
          return words.every((w) => text.includes(w));
        })
        .slice(0, q.limit);
    }
    case "ai_log_for": {
      const m = messages.find((x) => x.id === args.id);
      return journal().filter((e) => m && journalLetter.get(e.id) === m.id);
    }
    case "ai_log_letter":
      return journalLetter.get(args.id) ?? null;
    case "ai_log_undo": {
      const e = journal().find((x) => x.id === args.id);
      if (!e) throw new Error("LOG_GONE");
      const m = messages.find((x) => x.id === journalLetter.get(e.id));
      if (m) {
        if (e.actions.includes("read")) m.seen = false;
        if (e.actions.includes("flag")) m.flagged = false;
        if (e.actions.some((a) => a.startsWith("move:"))) m.folder = e.folder;
        changed();
      }
      e.undone = true;
      return e;
    }
    case "ai_log_delete":
      journalLines.splice(
        0,
        journalLines.length,
        ...(args.ids ? journal().filter((e) => !args.ids.includes(e.id)) : []),
      );
      journalCleared = !args.ids;
      return null;
    case "ai_note_delete":
      notes.splice(0, notes.length, ...notes.filter((n) => n.id !== args.id));
      return null;
    case "ai_rule_test":
      await new Promise((r) => setTimeout(r, 800));
      return { answer: "лист", outcome: 1 };
    case "ai_rule_run":
      return 20;
    case "labels_set":
      for (const m of messages.filter((x) => args.ids.includes(x.id)))
        m.labels = args.on
          ? [...m.labels.filter((l) => l !== args.label), args.label]
          : m.labels.filter((l) => l !== args.label);
      changed();
      return;
    case "label_counts":
      return settings.labels.map((l) => {
        const ms = messages.filter((m) => m.labels.includes(l.id));
        return { id: l.id, total: ms.length, unseen: ms.filter((m) => !m.seen).length };
      });
    case "template_save": {
      const tpl = { ...args.template, id: args.template.id || `tpl${Date.now()}` };
      const rest = settings.templates.filter((x) => x.id !== tpl.id);
      const at = settings.templates.findIndex((x) => x.id === tpl.id);
      if (at >= 0) rest.splice(at, 0, tpl);
      else rest.push(tpl);
      settings = { ...settings, templates: rest };
      emit("settings-changed", settings);
      return settings;
    }
    case "template_delete":
      settings = { ...settings, templates: settings.templates.filter((x) => x.id !== args.id) };
      emit("settings-changed", settings);
      return settings;
    case "open_settings":
      emit("open-settings", args.section);
      return;
    case "settings_set":
      settings = args.settings;
      emit("settings-changed", settings);
      emit("mcp-status", { running: settings.mcp.enabled, port: settings.mcp.port, error: null, exe: "vistivka" });
      return null;
    case "accounts_list":
      return accounts;
    case "folders_list":
      // Copies, as the real backend sends: the UI compares by reference.
      return folders.map((f) => ({ ...f }));
    case "messages_list":
      return list(args.req);
    case "message_files": {
      // As the real backend: each letter with files, in the order asked.
      const files = (args.ids as number[])
        .map((id) => messages.find((m) => m.id === id))
        .filter((m) => m?.hasAttachments)
        .flatMap((m, i) => [
          { messageId: m!.id, index: 0, name: "document.pdf", mime: "application/pdf", size: 248_000 },
          ...(i % 2
            ? [
                {
                  messageId: m!.id,
                  index: null,
                  name: `Рахунок ${m!.id}.xlsx`,
                  mime: "application/vnd.ms-excel",
                  size: 31_000,
                },
              ]
            : []),
        ]);
      return { files, missing: 0 };
    }
    case "history": {
      const a = String(args.address).toLowerCase();
      return (
        messages
          .filter((m) => !args.accountId || m.accountId === args.accountId)
          // As the app: deleted and spam letters are not in the history.
          .filter((m) => !["trash", "junk"].includes(roleOf(m.accountId, m.folder) ?? ""))
          .filter((m) => m.from.address.toLowerCase() === a || m.to.some((t) => t.address.toLowerCase() === a))
          .sort((x, y) => y.date - x.date)
          .map(strip)
      );
    }
    case "contacts_search": {
      const q = String(args.query).toLowerCase();
      const fromBook = people.flatMap((p) =>
        p.name.toLowerCase().includes(q) || p.emails.some((e) => e.value.includes(q))
          ? p.emails.map((e) => ({ name: p.name, address: e.value }))
          : [],
      );
      const fromMail = senders
        .filter(([n, a]) => n.toLowerCase().includes(q) || a.includes(q))
        .map(([name, address]) => ({ name, address }))
        .filter((c) => !fromBook.some((b) => b.address === c.address));
      return [...fromBook, ...fromMail].slice(0, 8);
    }
    case "contacts_list":
      return { books, people: [...people].sort((a, b) => a.name.localeCompare(b.name)) };
    case "contact_save": {
      const p = args.person as Person;
      const name = p.name.trim() || [p.first, p.last].filter(Boolean).join(" ") || p.emails[0]?.value || "";
      if (!name && !p.phones.some((x) => x.value.trim())) throw new Error("empty");
      const clean = {
        ...p,
        name,
        emails: p.emails.filter((e) => e.value.trim()),
        phones: p.phones.filter((x) => x.value.trim()),
        dirty: p.book !== "local",
        updated: Date.now(),
      };
      const saved = p.id ? clean : { ...clean, id: crypto.randomUUID() };
      people = [...people.filter((x) => x.id !== saved.id), saved];
      emit("contacts-changed", null);
      if (saved.dirty)
        setTimeout(() => {
          people = people.map((x) => (x.id === saved.id ? { ...x, dirty: false } : x));
          books[0].synced = Date.now();
          emit("contacts-changed", null);
        }, 1500);
      return saved;
    }
    case "contacts_delete":
      people = people.filter((p) => !(args.ids as string[]).includes(p.id));
      return null;
    case "contacts_import":
      await delay(400);
      people.push(
        person({ name: "Олег Коваль", emails: [{ value: "oleh@koval.example", label: "" }], book: String(args.book) }),
      );
      return { added: 1, updated: 0 };
    case "contacts_export":
      return null;
    case "carddav_discover":
      await delay(700);
      if (!args.user) throw new Error("the server did not accept the user name or password");
      return [
        { url: "https://dav.example.com/addressbooks/me/personal/", name: "Personal", readOnly: false },
        { url: "https://dav.example.com/addressbooks/me/shared/", name: "Shared with me", readOnly: true },
      ];
    case "carddav_add": {
      const b = { ...(args.book as AddressBook), id: crypto.randomUUID(), synced: Date.now() };
      books.push(b);
      return b;
    }
    case "carddav_remove": {
      const i = books.findIndex((b) => b.id === args.id);
      if (i >= 0) books.splice(i, 1);
      people = people.filter((p) => p.book !== args.id);
      return null;
    }
    case "contacts_sync":
      await delay(800);
      for (const b of books) b.synced = Date.now();
      return { books, people };
    case "message_get": {
      const m = messages.find((x) => x.id === args.id);
      if (!m) throw "message not found";
      if (!m.seen && !args.peek) {
        m.seen = true;
        setTimeout(changed, 100);
      }
      const full: MessageFull = {
        ...strip(m),
        cc: [],
        replyTo: [],
        messageId: `demo-${m.id}@example.com`,
        html: m.html,
        text: null,
        attachments: m.hasAttachments
          ? [{ index: 0, filename: "document.pdf", contentType: "application/pdf", size: 248_000 }]
          : [],
        hasRemoteContent: m.html.includes("https://tracker"),
        invite: m.subject.startsWith("Зустріч у четвер"),
      };
      return full;
    }
    case "messages_set_seen":
      messages.forEach((m) => args.ids.includes(m.id) && (m.seen = args.seen));
      changed();
      return null;
    case "messages_set_flagged":
      messages.forEach((m) => args.ids.includes(m.id) && (m.flagged = args.flagged));
      changed();
      return null;
    case "messages_archive":
      move(args.ids, "all");
      return null;
    case "messages_delete":
      chats.splice(0, chats.length, ...chats.filter((c) => !args.ids.some((id: number) => c.place === `m:${id}`)));
      move(args.ids, "trash");
      return null;
    case "messages_spam":
      // Inside Spam it means "not spam", as in the backend.
      for (const m of messages.filter((x) => args.ids.includes(x.id))) {
        const role = folders.find((f) => f.accountId === m.accountId && f.path === m.folder)?.role;
        move([m.id], role === "junk" ? "inbox" : "junk");
      }
      return null;
    case "message_headers":
    case "message_source": {
      const m = messages.find((x) => x.id === args.id);
      if (!m) throw "message not found";
      const head = [
        `Return-Path: <${m.from.address}>`,
        `Received: from mx.example.net (mx.example.net [203.0.113.7])\r\n\tby mail.example.com with ESMTPS id demo${m.id}`,
        `Authentication-Results: mail.example.com;\r\n\tspf=pass smtp.mailfrom=${m.from.address};\r\n\tdkim=pass header.d=example.net; dmarc=${m.id % 5 === 0 ? "fail" : "pass"}`,
        `From: ${m.from.name} <${m.from.address}>`,
        `To: ${m.to.map((a) => a.address).join(", ")}`,
        `Subject: ${m.subject}`,
        `Date: ${new Date(m.date).toUTCString()}`,
        `Message-ID: <demo-${m.id}@example.com>`,
        "X-Mailer: Demo Mailer 2.1",
        "MIME-Version: 1.0",
        'Content-Type: text/html; charset="utf-8"',
      ].join("\r\n");
      if (cmd === "message_headers") return { raw: head, size: 4096 + m.html.length };
      const text = `${head}\r\n\r\n${m.html}`;
      return { text, size: text.length, truncated: false };
    }
    case "message_save_eml":
    case "message_save_pdf": {
      await delay(300);
      const m = messages.find((x) => x.id === args.id);
      return `C:\\Users\\demo\\Downloads\\${m?.subject ?? "message"}.${cmd === "message_save_eml" ? "eml" : "pdf"}`;
    }
    case "sender_block": {
      const entry = String(args.entry).trim().toLowerCase();
      settings = {
        ...settings,
        blockedSenders: [...settings.blockedSenders.filter((e) => e !== entry), ...(args.blocked ? [entry] : [])],
      };
      emit("settings-changed", settings);
      let moved = 0;
      if (args.blocked) {
        const hit = (a: string) =>
          entry.startsWith("@") ? a.toLowerCase().endsWith(entry) : a.toLowerCase() === entry;
        const ids = messages.filter((m) => m.folder === "INBOX" && hit(m.from.address)).map((m) => m.id);
        moved = ids.length;
        if (moved) move(ids, "junk");
      }
      return { settings, moved };
    }
    case "messages_move":
      messages.forEach((m) => args.ids.includes(m.id) && (m.folder = args.path));
      changed();
      return null;
    case "account_autoconfig": {
      const domain = String(args.email).split("@")[1] ?? "";
      const gmail = domain === "gmail.com";
      return {
        imap: { host: gmail ? "imap.gmail.com" : `imap.${domain}`, port: 993, security: "ssl", username: args.email },
        smtp: { host: gmail ? "smtp.gmail.com" : `smtp.${domain}`, port: 465, security: "ssl", username: args.email },
        source: gmail ? "preset" : "guess",
        note: gmail ? "hint.gmail" : null,
      };
    }
    case "account_test":
      await delay(700);
      return null;
    case "oauth_info": {
      const google = /^imap\.(gmail|googlemail)\.com$/i.test(String(args.imapHost).trim());
      return { provider: google ? "google" : null, ready: google && !!settings.googleClientId, builtin: false };
    }
    case "oauth_begin": {
      const flowId = `demo${Date.now()}`;
      // Demo: pretend the browser comes back after a few seconds.
      setTimeout(
        () => emit("oauth-done", { flowId, ok: true, email: args.email || "demo@example.com", error: null }),
        6000,
      );
      return {
        flowId,
        url: `https://accounts.google.com/o/oauth2/v2/auth?client_id=${encodeURIComponent(settings.googleClientId)}&redirect_uri=http%3A%2F%2F127.0.0.1%3A53682&response_type=code&scope=https%3A%2F%2Fmail.google.com%2F%20openid%20email&login_hint=${encodeURIComponent(args.email)}`,
      };
    }
    case "oauth_complete":
      return String(args.input).includes("code")
        ? { flowId: args.flowId, ok: true, email: "demo@example.com", error: null }
        : { flowId: args.flowId, ok: false, email: null, error: "invalid_grant Malformed auth code." };
    case "oauth_cancel":
      return null;
    case "account_trust_sender": {
      const acc = accounts.find((a) => a.id === args.accountId)!;
      const addr = String(args.address).toLowerCase();
      acc.trustedSenders = acc.trustedSenders.filter((a) => a !== addr);
      if (args.trusted) acc.trustedSenders.push(addr);
      return acc;
    }
    case "account_save": {
      const input = args.input;
      const existing = accounts.find((a) => a.id === input.id);
      const { password: _p, oauthFlow: _f, ...rest } = input;
      // Signed in to Google again: now with calendars and contacts allowed.
      if (existing && input.oauthFlow) davGranted.add(existing.id);
      if (existing) Object.assign(existing, rest);
      else accounts.push({ ...rest, id: `a${accounts.length + 1}`, isDefault: false });
      changed();
      return existing ?? accounts[accounts.length - 1];
    }
    case "account_cache_size": {
      const mine = messages.filter((m) => m.accountId === args.id);
      return { bytes: mine.reduce((n, m) => n + 900 + m.preview.length * 2, 0), messages: mine.length };
    }
    case "account_clear_cache":
      changed();
      return null;
    case "account_delete": {
      const i = accounts.findIndex((a) => a.id === args.id);
      if (i >= 0) accounts.splice(i, 1);
      changed();
      return null;
    }
    case "mcp_status":
      return {
        running: settings.mcp.enabled,
        port: settings.mcp.port,
        error: null,
        exe: String.raw`C:\Program Files\Vistivka\vistivka.exe`,
      };
    case "mcp_token":
      if (args.renew) mcpToken = `lst_${Math.random().toString(36).slice(2)}${Math.random().toString(36).slice(2)}`;
      return mcpToken;
    case "mcp_asks":
      return demoAsks();
    case "update_source":
      return {
        current: "0.1.0",
        address: "https://github.com/vistivka/vistivka/releases/latest/download/latest.json",
        checked: updateChecked,
        ready: null,
      };
    case "update_check":
      await delay(600);
      updateChecked = Date.now();
      return {
        current: "0.1.0",
        version: "0.2.0",
        date: Date.now() - 86400_000,
        notes: "Календар і контакти.\nВиправлення в пошуку.",
      };
    case "update_install": {
      const total = 9_400_000;
      for (let got = 0; got < total; got += 1_300_000) {
        emit("update-progress", [got, total]);
        await delay(150);
      }
      throw new Error("demo: nothing to install in the browser preview");
    }
    case "mcp_grants":
      return mcpGrants;
    case "mcp_revoke":
      mcpGrants = mcpGrants.filter((g) => g.id !== args.id);
      return mcpGrants;
    case "mcp_clients":
      return mcpClients.map((c) => ({ ...c }));
    case "mcp_client_connect": {
      const c = mcpClients.find((x) => x.key === args.key);
      if (c) c.connected = args.on;
      return mcpClients.map((x) => ({ ...x }));
    }
    case "mcp_save_dir":
      return args.pick ? String.raw`D:\Документи\Вкладення` : String.raw`C:\Users\demo\Downloads\Vistivka`;
    case "mcp_answer":
      return;
    case "mcp_activity": {
      const now = Date.now();
      return [
        {
          at: now - 60_000,
          client: "Claude Code",
          tool: "get_message",
          detail: "Виписка за листопад",
          count: null,
          error: null,
        },
        {
          at: now - 70_000,
          client: "Claude Code",
          tool: "search_messages",
          detail: "банк · inbox",
          count: 3,
          error: null,
        },
        { at: now - 80_000, client: "Claude Code", tool: "list_accounts", detail: "", count: 3, error: null },
      ];
    }
    case "accounts_reorder": {
      const ids: string[] = args.ids;
      accounts.sort((x, y) => ids.indexOf(x.id) - ids.indexOf(y.id));
      changed();
      return null;
    }
    case "account_set_default":
      accounts.forEach((a) => (a.isDefault = a.id === args.id));
      changed();
      return null;
    case "compose_open": {
      const src = messages.find((m) => m.id === args.req.messageId);
      const init: ComposeInit = {
        mode: args.req.mode,
        accountId: src?.accountId ?? args.req.accountId ?? "a1",
        to: args.req.mode === "forward" ? "" : src ? `${src.from.name} <${src.from.address}>` : (args.req.to ?? ""),
        cc: "",
        subject: src ? `${args.req.mode === "forward" ? "Fwd:" : "Re:"} ${src.subject}` : "",
        html: src
          ? `${args.req.prefill ?? "<p><br></p>"}<blockquote style="border-left:2px solid #9ca3af;padding-left:1ex;margin:0">${src.html}</blockquote>`
          : "",
        inReplyTo: null,
        references: null,
        sourceMessageId: src?.id ?? null,
        forwardAttachments: [],
        forwardSelected: [],
        bcc: "",
        attachments: [],
        replied: args.req.mode === "reply" || args.req.mode === "replyAll",
        draftId: `<demo-${Date.now()}@example.com>`,
        onServer: args.req.mode === "draft",
      };
      localStorage.setItem("vistivka.demo.compose", JSON.stringify(init));
      window.open(`${location.pathname}#compose`, "_blank", "width=920,height=720");
      return null;
    }
    case "compose_init":
      return (
        JSON.parse(localStorage.getItem("vistivka.demo.compose") ?? "null") ?? {
          mode: "new",
          accountId: "a1",
          to: "",
          cc: "",
          subject: "",
          html: "",
          inReplyTo: null,
          references: null,
          sourceMessageId: null,
          forwardAttachments: [],
          forwardSelected: [],
          bcc: "",
          attachments: [],
          replied: false,
          draftId: "<demo@example.com>",
          onServer: false,
        }
      );
    case "draft_save":
      // The demo "server" answers a moment later.
      setTimeout(
        () =>
          emit("draft-pushed", {
            draftId: args.message.draftId,
            accountId: args.message.accountId,
            ok: true,
            offline: false,
            error: null,
          }),
        600,
      );
      return null;
    case "draft_discard":
      return null;
    case "drafts_waiting":
      return [];
    case "draft_open_waiting":
      return null;
    case "search_server": {
      await delay(900);
      const q = String(args.query).toLowerCase();
      const found = messages.filter((m) => (m.html + m.subject + m.preview).toLowerCase().includes(q)).map(strip);
      return { messages: found, truncated: false, failed: [] };
    }
    case "messages_by_ids":
      return messages.filter((m) => (args.ids as number[]).includes(m.id)).map(strip);
    case "compose_pick_files":
      return [];
    case "compose_send":
      await delay(500);
      return { queued: false };
    case "outbox_list":
      return outbox;
    case "notify_test":
    case "sync_account":
      return null;
    case "transfer_export":
      await delay(400);
      return args.settings ? String.raw`C:\Users\demo\Documents\Vistivka 2026-12-10.vistivka` : null;
    case "transfer_open":
      return {
        path: String.raw`C:\Users\demo\Documents\Vistivka 2026-12-01.vistivka`,
        exported: "2026-12-01T10:00:00Z",
        accounts: [
          ...accounts.map((a) => ({ id: a.id, email: a.email, name: a.name, color: a.color, exists: true })),
          { id: "x1", email: "olena@example.net", name: "ukr.net", color: "#a855f7", exists: false },
        ],
        settings: true,
        secrets: true,
      };
    case "transfer_import":
      await delay(500);
      if (args.password === "wrong") throw "wrong-password";
      return {
        added: args.accounts.filter((id: string) => id === "x1"),
        skipped: [],
        needPassword: args.password ? [] : ["x1"],
        settings: args.settings,
      };
    case "foreign_scan":
      await delay(200);
      return tbAccounts();
    case "foreign_scan_folder":
      return null;
    case "foreign_import": {
      const added: string[] = [];
      for (const f of args.accounts as ForeignAccount[]) {
        const id = `a${accounts.length + 1}`;
        accounts.push({
          id,
          email: f.email,
          name: f.name,
          displayName: f.displayName,
          color: "#a855f7",
          imap: f.imap,
          smtp: f.smtp,
          signature: f.signature,
          saveSent: true,
          enabled: true,
          isDefault: false,
          oauth: f.oauth,
          trustedSenders: [],
        });
        added.push(id);
      }
      changed();
      return { added, skipped: [], needPassword: added, settings: false };
    }
    case "transfer_status":
      return transfer ? { ...transfer } : null;
    case "transfer_reveal":
      return null;
    case "transfer_cancel":
      if (transfer?.state === "running") {
        transfer.state = "cancelled";
        emit("mail-transfer", { ...transfer });
      }
      return null;
    case "mail_export":
      return runTransfer("export", args.accountId, 180, {
        current: "Входящие",
        path: String.raw`C:\Users\demo\Documents\olena@example.com 2026-12-10`,
      });
    case "mail_import_pick":
      return args.folder
        ? [
            { path: String.raw`C:\export\1.eml`, name: "1.eml", size: 24_000, kind: "eml" },
            { path: String.raw`C:\export\2.eml`, name: "2.eml", size: 51_000, kind: "eml" },
          ]
        : [
            {
              path: String.raw`C:\Takeout\All mail Including Spam and Trash.mbox`,
              name: "All mail Including Spam and Trash.mbox",
              size: 7_340_000,
              kind: "mbox",
            },
          ];
    case "mail_import":
      return runTransfer("import", args.accountId, 120, { current: "All mail.mbox", folder: args.folder });
    case "autostart_get":
      return autostart;
    case "autostart_set":
      autostart = args.on ? { on: true, hidden: !!args.hidden } : { on: false, hidden: false };
      return autostart;
    case "main_ready":
      return null;
    case "secret_set":
      if (args.value) secrets.add(args.key);
      else secrets.delete(args.key);
      return null;
    case "secrets_known":
      return (args.keys as string[]).filter((k) => secrets.has(k));
    case "channel_test":
      await delay(600);
      if (!args.secret && !secrets.has(`channel:${args.channel.id}`) && args.channel.kind !== "ntfy")
        throw "bot token is not set";
      relay[args.channel.id] = { lastOk: Math.floor(Date.now() / 1000), lastError: null, errorAt: null };
      return null;
    case "telegram_chats":
      await delay(500);
      return [
        { id: "123456789", title: "Demo User" },
        { id: "-1001234567890", title: "Mail alerts" },
      ];
    case "ai_test":
      await delay(900);
      return "Привіт! Зв'язок є, я на місці.";
    case "ai_models": {
      await delay(700);
      const conn = args.conn as AiConnection;
      if (conn.api === "anthropic")
        return [
          { id: "claude-opus-5-5", name: "Claude Opus 5.5" },
          { id: "claude-sonnet-5-5", name: "Claude Sonnet 5.5" },
          { id: "claude-haiku-5-5", name: "Claude Haiku 5.5" },
          { id: "claude-fable-5-2", name: "Claude Fable 5.2" },
        ];
      if (!conn.url.trim()) throw new Error("address is empty");
      return ["gpt-5.1", "gpt-5.1-mini", "llama3.2:latest", "qwen3:14b"].map((id) => ({ id, name: id }));
    }
    case "relay_status":
      return relay;
    case "folder_mark_read":
      messages.forEach((m) => m.accountId === args.accountId && m.folder === args.path && (m.seen = true));
      changed();
      return null;
    case "folder_empty":
      await delay(400);
      for (let i = messages.length - 1; i >= 0; i--)
        if (messages[i].accountId === args.accountId && messages[i].folder === args.path) messages.splice(i, 1);
      changed();
      return null;
    case "outbox_delete":
      outbox = outbox.filter((o) => o.id !== args.id);
      emit("outbox-changed", { queued: null, sent: null });
      return null;
    case "outbox_send": {
      await delay(700);
      const item = outbox.find((o) => o.id === args.id);
      outbox = outbox.filter((o) => o.id !== args.id);
      emit("outbox-changed", { queued: null, sent: item?.subject ?? "" });
      return null;
    }
    case "sync_all":
    case "sync_folder":
    case "open_external":
    case "attachment_open":
    case "app_quit":
      return null;
    case "attachment_save":
      return null;
    case "load_older":
      return 0;
    default:
      throw new Error(`demo backend: unknown command ${cmd}`);
  }
}
