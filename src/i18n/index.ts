import cs from "./cs";
import de from "./de";
import en, { type Dict } from "./en";
import es from "./es";
import fr from "./fr";
import it from "./it";
import nl from "./nl";
import pl from "./pl";
import pt from "./pt";
import ru from "./ru";
import uk from "./uk";

const dicts = { en, uk, cs, de, es, fr, it, nl, pl, pt, ru } satisfies Record<string, Dict>;

export type Lang = keyof typeof dicts;
export type Key = keyof Dict;

/** Each language by its own name: English first, then the rest by name, Latin letters before Cyrillic whatever the system language. */
export const LANGUAGES: { code: Lang; name: string }[] = (Object.keys(dicts) as Lang[])
  .map((code) => ({ code, name: dicts[code]["lang.name"] }))
  .sort((a, b) => (a.code === "en" ? -1 : b.code === "en" ? 1 : a.name.localeCompare(b.name, "en")));

const isLang = (code: string | undefined): code is Lang => !!code && Object.hasOwn(dicts, code);

/** Resolve "auto" against the OS / webview language; English when none of its languages is here. */
export function resolveLang(setting: string | undefined): Lang {
  if (isLang(setting)) return setting;
  for (const l of navigator.languages ?? [navigator.language]) {
    const code = l.toLowerCase().slice(0, 2);
    if (isLang(code)) return code;
  }
  return "en";
}

export function translate(lang: Lang, key: Key, vars?: Record<string, string | number>): string {
  let s = dicts[lang][key] ?? en[key] ?? key;
  if (vars) for (const [k, v] of Object.entries(vars)) s = s.replaceAll(`{${k}}`, String(v));
  return s;
}

/** The locale for dates and numbers. Portuguese is written the Brazilian way. */
export const LOCALES: Record<Lang, string> = {
  en: "en-GB",
  uk: "uk-UA",
  cs: "cs-CZ",
  de: "de-DE",
  es: "es-ES",
  fr: "fr-FR",
  it: "it-IT",
  nl: "nl-NL",
  pl: "pl-PL",
  pt: "pt-BR",
  ru: "ru-RU",
};

/** Dates and times as the interface's language writes them: one English everywhere, not the system's US one here and British there. */
export const localeOf = (lang: string): string => LOCALES[lang as Lang] ?? lang;
