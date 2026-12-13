// Writes latest.json, the file installed copies read to find an update, from the signed update files of a
// release, and uploads it to that release:
//
//   GH_TOKEN=... node scripts/latest-json.mjs <release id> [--upload]
//
// Without --upload it only prints the file. Every system needs its update file and that file's signature:
// if one is missing, it fails, since a release without it would leave those copies without updates.

const [id, flag] = process.argv.slice(2);
const repo = process.env.GITHUB_REPOSITORY || "vistivka/vistivka";
const token = process.env.GH_TOKEN;
if (!id || !token) {
  console.error("usage: GH_TOKEN=... node scripts/latest-json.mjs <release id> [--upload]");
  process.exit(1);
}

const headers = { Authorization: `Bearer ${token}`, "X-GitHub-Api-Version": "2022-11-28" };
const api = (path, init = {}) =>
  fetch(`https://api.github.com/repos/${repo}${path}`, { ...init, headers: { ...headers, ...init.headers } });

// Update file -> the keys the updater looks up: `os-arch-bundle` first, then plain `os-arch`.
const KINDS = [
  { file: /_x64-setup\.exe$/, keys: ["windows-x86_64-nsis", "windows-x86_64"] },
  {
    file: /_universal\.app\.tar\.gz$/,
    keys: ["darwin-aarch64-app", "darwin-x86_64-app", "darwin-aarch64", "darwin-x86_64"],
  },
  { file: /_amd64\.AppImage$/, keys: ["linux-x86_64-appimage", "linux-x86_64"] },
  { file: /_amd64\.deb$/, keys: ["linux-x86_64-deb"] },
  { file: /\.x86_64\.rpm$/, keys: ["linux-x86_64-rpm"] },
];

// Returns the exit code: process.exit() with connections still open crashes Node on Windows.
async function main() {
  const response = await api(`/releases/${id}`);
  const release = await response.json();
  if (!response.ok) {
    console.error(`release ${id}: ${release.message}`);
    return 1;
  }

  const platforms = {};
  const missing = [];
  for (const kind of KINDS) {
    const file = release.assets.find((a) => kind.file.test(a.name));
    const sig = file && release.assets.find((a) => a.name === `${file.name}.sig`);
    if (!sig) {
      missing.push(file ? `${file.name}.sig` : String(kind.file));
      continue;
    }
    const download = await api(`/releases/assets/${sig.id}`, { headers: { Accept: "application/octet-stream" } });
    const signature = (await download.text()).trim();
    const url = `https://github.com/${repo}/releases/download/${release.tag_name}/${encodeURIComponent(file.name)}`;
    for (const key of kind.keys) platforms[key] = { signature, url };
  }
  if (missing.length) {
    console.error(`release ${release.tag_name} lacks: ${missing.join(", ")}`);
    return 1;
  }

  const json = `${JSON.stringify(
    {
      version: release.tag_name.replace(/^v/, ""),
      notes: release.body ?? "",
      pub_date: new Date().toISOString(),
      platforms,
    },
    null,
    2,
  )}\n`;

  if (flag !== "--upload") {
    process.stdout.write(json);
    return 0;
  }

  const old = release.assets.find((a) => a.name === "latest.json");
  if (old) await api(`/releases/assets/${old.id}`, { method: "DELETE" });
  const upload = await fetch(`https://uploads.github.com/repos/${repo}/releases/${id}/assets?name=latest.json`, {
    method: "POST",
    headers: { ...headers, "Content-Type": "application/json" },
    body: json,
  });
  if (!upload.ok) {
    console.error(`upload of latest.json: ${upload.status} ${await upload.text()}`);
    return 1;
  }
  console.log(`latest.json for ${release.tag_name}: ${Object.keys(platforms).join(", ")}`);
  return 0;
}

process.exitCode = await main();
