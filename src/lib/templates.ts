/** Fields a template may hold, filled in when it is inserted. */
export const TEMPLATE_FIELDS = ["{to}", "{toFirst}", "{me}", "{date}"] as const;

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** The name of the first recipient in a "To" field: "Olena Koval <o@x>" -> "Olena Koval", "o.koval@x" -> "O.koval". */
export function firstRecipientName(to: string): string {
  const first =
    to
      .split(/[,;]/)
      .map((s) => s.trim())
      .find(Boolean) ?? "";
  const m = first.match(/^"?([^"<]*?)"?\s*<[^>]*>$/);
  const name = m?.[1]?.trim();
  if (name) return name;
  const local = first.replace(/[<>]/g, "").split("@")[0] ?? "";
  return local ? local[0].toUpperCase() + local.slice(1) : "";
}

export interface TemplateContext {
  to: string;
  me: string;
  locale: string;
}

/** The template's text with its fields filled in (unknown ones are left as they are). */
export function fillTemplate(text: string, ctx: TemplateContext, html: boolean): string {
  const name = firstRecipientName(ctx.to);
  const values: Record<string, string> = {
    "{to}": name,
    "{toFirst}": name.split(/\s+/)[0] ?? "",
    "{me}": ctx.me,
    "{date}": new Date().toLocaleDateString(ctx.locale, { day: "numeric", month: "long", year: "numeric" }),
  };
  return text.replace(/\{(to|toFirst|me|date)\}/g, (f) => (html ? escapeHtml(values[f]) : values[f]));
}
