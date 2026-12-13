// The demo's OpenPGP commands: a key of one's own and one of someone else's.
import type { ComposeKeys, KeyInfo, PgpView } from "./types";

type Emit = (event: string, payload: unknown) => void;

const day = 86_400_000;
const key = (fingerprint: string, name: string, email: string, secret: boolean, source: string): KeyInfo => ({
  fingerprint,
  userIds: [`${name} <${email}>`],
  emails: [email],
  name,
  created: Date.now() - 200 * day,
  expires: null,
  revoked: false,
  expired: false,
  algorithm: "Ed25519 + X25519",
  canEncrypt: true,
  canSign: true,
  secret,
  locked: false,
  source,
  added: Date.now() - 200 * day,
});

let keys: KeyInfo[] = [
  key("8F3A1C2E9B7D4F6A0C1E3B5D7F9A2C4E6B8D0F1A", "Олена Демченко", "olena@example.com", true, "generated"),
  key("2B4D6F8A0C1E3A5C7E9B1D3F5A7C9E0B2D4F6A8C", "Андрій Коваль", "andriy.koval@example.com", false, "wkd"),
];
let sign = false;
let autocrypt = true;

const emailsIn = (list: string) =>
  list
    .split(/[,;]/)
    .map((s) => (/<([^>]+)>/.exec(s)?.[1] ?? s).trim().toLowerCase())
    .filter((s) => s.includes("@"));

/** undefined for any other command. */
export function pgpCommand(cmd: string, args: Record<string, any>, emit: Emit): unknown {
  const changed = () => setTimeout(() => emit("pgp-changed", null), 30);
  switch (cmd) {
    case "pgp_keys":
      return { keys: keys.map((k) => ({ ...k })), sign, autocrypt };
    case "pgp_settings":
      sign = args.sign;
      autocrypt = args.autocrypt;
      return null;
    case "pgp_generate": {
      const hex = Array.from({ length: 40 }, () => "0123456789ABCDEF"[Math.floor(Math.random() * 16)]).join("");
      const k = key(hex, "", `${args.accountId}@demo`, true, "generated");
      keys = [...keys, k];
      changed();
      return k;
    }
    case "pgp_import":
    case "pgp_lookup":
    case "pgp_export":
      return null;
    case "pgp_unlock":
      return true;
    case "pgp_delete":
      keys = keys.filter((k) => k.fingerprint !== args.fingerprint);
      changed();
      return null;
    case "pgp_public":
      return "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n(demo)\n-----END PGP PUBLIC KEY BLOCK-----\n";
    case "pgp_compose": {
      const known = new Set(keys.flatMap((k) => k.emails));
      const r: ComposeKeys = {
        own: keys.find((k) => k.secret) ?? null,
        missing: [args.to, args.cc, args.bcc].flatMap((l: string) => emailsIn(l ?? "")).filter((a) => !known.has(a)),
        signDefault: sign,
      };
      return r;
    }
    case "pgp_open": {
      const v: PgpView = {
        encrypted: false,
        problem: "",
        detail: "",
        key: null,
        html: null,
        text: null,
        attachments: [],
        hasRemote: false,
        subject: null,
        signatures: [],
        found: [],
      };
      return v;
    }
    case "draft_unshare":
      return null;
    default:
      return undefined;
  }
}
