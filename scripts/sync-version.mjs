// `npm version 0.2.0` runs this after updating package.json: the same number
// goes into Cargo.toml and Cargo.lock (tauri.conf.json reads package.json).
import { execSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const { version } = JSON.parse(readFileSync("package.json", "utf8"));

const replaceOnce = (path, pattern, to) => {
  const text = readFileSync(path, "utf8");
  if (!pattern.test(text)) throw new Error(`no version found in ${path}`);
  writeFileSync(path, text.replace(pattern, to));
};

replaceOnce("src-tauri/Cargo.toml", /^version = "[^"]*"/m, `version = "${version}"`);
replaceOnce("src-tauri/Cargo.lock", /(name = "vistivka"\nversion = )"[^"]*"/, `$1"${version}"`);
console.log(`version ${version}: package.json, Cargo.toml, Cargo.lock`);

// Inside git (npm version commits and tags): the Rust files go into that commit.
try {
  execSync("git add src-tauri/Cargo.toml src-tauri/Cargo.lock", { stdio: "ignore" });
} catch {
  // Not a git repository yet.
}
