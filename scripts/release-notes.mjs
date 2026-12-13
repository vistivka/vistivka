// Prints the CHANGELOG.md section of a version: `node scripts/release-notes.mjs v0.2.0`.
// Fails if the tag does not match package.json or the section is missing.
import { readFileSync } from "node:fs";

const tag = process.argv[2] ?? "";
const version = tag.replace(/^v/, "");
const pkg = JSON.parse(readFileSync("package.json", "utf8")).version;
if (version !== pkg) {
  console.error(`tag ${tag} does not match package.json version ${pkg}`);
  process.exit(1);
}

const lines = readFileSync("CHANGELOG.md", "utf8").split(/\r?\n/);
const start = lines.findIndex((l) => l.startsWith(`## [${version}]`) || l.startsWith(`## ${version}`));
if (start < 0) {
  console.error(`CHANGELOG.md has no "## [${version}]" section`);
  process.exit(1);
}
const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
const body = lines
  .slice(start + 1, end < 0 ? undefined : end)
  .filter((l) => !/^\[[^\]]+\]: /.test(l))
  .join("\n")
  .trim();
console.log(body);
