// `npm install` runs this: git hooks are set up only in a git repository
// (and not in CI), so installing never fails in a plain folder.
import { execSync } from "node:child_process";
import { existsSync } from "node:fs";

if (existsSync(".git") && !process.env.CI) {
  execSync("npx lefthook install", { stdio: "inherit" });
}
