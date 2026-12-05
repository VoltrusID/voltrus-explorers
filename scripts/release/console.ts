// Records a release in the Voltrus console (D1 voltrus-console, table
// app_releases): what console.voltrus.id/app/whats-new and the Licenses page
// download dialog show. Idempotent: publishing a version again updates its
// notes and files and keeps its date.
//
//   bun scripts/release/console.ts publish <app> <version> [--source dl|github|appstore]
//                                  [--released-at ISO] [--dry-run]
//   bun scripts/release/console.ts notes <app> <version> [--plain]
//
// publish-direct.sh and publish-plc.sh run `publish` after the files are on the
// download worker; GitHub and Mac App Store releases run it by hand
// (docs/release.md). Notes come from changes/released/<app>/<version>.md.
// Files and date come from the source: dl = the download worker's /downloads
// (must already serve <version>), github = the release's assets
// (gh release view), appstore = the App Store listing (must show <version>).
// Writes with your own Cloudflare login (`npx wrangler login` or
// CLOUDFLARE_API_TOKEN), like the publish scripts; nothing is stored in CI.
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { APPS, TARGETS, type App, type Source } from "./apps.ts";
import { plainNotes, releasedPath } from "./notes.ts";

const root = resolve(import.meta.dirname, "../..");
const ACCOUNT_ID = "b7e6f8457bd39fa37a7eea5249799754";
const CONSOLE_DB = { name: "voltrus-console", id: "e17ec780-a087-4eec-ac1c-4d80bfc7a3d4" };

export interface Platform {
  platform: string;
  filename: string;
  size: number;
  url?: string;
}

export const versionNum = (v: string) => {
  const [a, b, c] = v.split(".").map(Number) as [number, number, number];
  return a * 1_000_000 + b * 1_000 + c;
};

const sql = (s: string | null) => (s === null ? "NULL" : `'${s.replace(/'/g, "''")}'`);

/** The upsert for one release; a republish keeps the first released_at. */
export function releaseSql(r: {
  slug: string;
  version: string;
  notes: string | null;
  dl: string;
  platforms: Platform[];
  releasedAt: number;
}): string {
  return (
    "INSERT INTO app_releases (id, app_slug, version, version_num, notes_md, dl_base, platforms, released_at) VALUES (" +
    [sql(`${r.slug}@${r.version}`), sql(r.slug), sql(r.version), versionNum(r.version), sql(r.notes), sql(r.dl),
      sql(JSON.stringify(r.platforms)), Math.round(r.releasedAt)].join(", ") +
    ") ON CONFLICT (app_slug, version) DO UPDATE SET notes_md = excluded.notes_md, platforms = excluded.platforms," +
    " dl_base = excluded.dl_base;"
  );
}

/** /downloads of a dl worker → the files of <version> (update packages left out). */
export function dlPlatforms(downloads: unknown, version: string): Platform[] {
  const files = (downloads as { files?: Record<string, { filename?: string; size?: number; version?: string }> })?.files ?? {};
  return Object.entries(files)
    .filter(([p, f]) => f.version === version && !p.endsWith("-update"))
    .map(([platform, f]) => ({ platform, filename: f.filename ?? "", size: f.size ?? 0 }));
}

/** GitHub release assets → platforms, each with its download url. Checksums and unknown files are left out. */
export function githubPlatforms(assets: { name: string; size: number; url: string }[]): Platform[] {
  const out: Platform[] = [];
  for (const a of assets) {
    const n = a.name.toLowerCase();
    const arm = /arm64|aarch64/.test(n);
    const platform = n.endsWith(".dmg")
      ? "macos-universal"
      : n.endsWith(".exe") || n.endsWith(".msi")
        ? arm ? "windows-aarch64" : "windows-x86_64"
        : n.endsWith(".zip") && n.includes("windows")
          ? arm ? "windows-aarch64-portable" : "windows-x86_64-portable"
          : n.endsWith(".deb") || n.endsWith(".appimage")
            ? arm ? "linux-aarch64" : "linux-x86_64"
            : null;
    if (platform) out.push({ platform, filename: a.name, size: a.size, url: a.url });
  }
  return out;
}

/** The notes for <app> <version>; TARGETS share another app's notes. */
export function readNotes(app: string, version: string): string | null {
  const notesApp = TARGETS[app]?.notesApp ?? app;
  const file = join(root, releasedPath(notesApp, version));
  return existsSync(file) ? readFileSync(file, "utf8").trim() : null;
}

function target(app: string): App {
  const t = APPS[app] ?? TARGETS[app];
  if (!t) throw new Error(`unknown app ${app}; known: ${[...Object.keys(APPS), ...Object.keys(TARGETS)].join(", ")}`);
  return t;
}

async function filesAndDate(app: App, version: string, source: Source): Promise<{ platforms: Platform[]; at?: number }> {
  if (source === "dl") {
    const res = await fetch(`${app.dl}/downloads`);
    if (!res.ok) throw new Error(`${app.dl}/downloads answered ${res.status}`);
    const platforms = dlPlatforms(await res.json(), version);
    if (!platforms.length) throw new Error(`${app.dl} does not serve ${version} yet; publish the files first`);
    return { platforms };
  }
  if (source === "github") {
    const tag = (app.tag ?? `${app.dir}-v{v}`).replace("{v}", version);
    const r = JSON.parse(
      execFileSync("gh", ["release", "view", tag, "-R", "VoltrusID/voltrus-explorers", "--json", "assets,publishedAt"], {
        encoding: "utf8",
      }),
    ) as { assets: { name: string; size: number; url: string }[]; publishedAt: string };
    const platforms = githubPlatforms(r.assets);
    if (!platforms.length) throw new Error(`GitHub release ${tag} has no installable files`);
    return { platforms, at: Date.parse(r.publishedAt) };
  }
  const conf = JSON.parse(readFileSync(join(root, `apps/${app.dir}/src-tauri/tauri.conf.json`), "utf8")) as { identifier: string };
  const res = await fetch(`https://itunes.apple.com/lookup?bundleId=${encodeURIComponent(conf.identifier)}&entity=macSoftware`);
  const hit = ((await res.json()) as { results?: { version?: string; trackViewUrl?: string; currentVersionReleaseDate?: string }[] })
    .results?.[0];
  if (!hit?.trackViewUrl) throw new Error(`${conf.identifier} is not on the App Store`);
  if (hit.version !== version) throw new Error(`the App Store shows ${hit.version}, not ${version}; run this once it is live`);
  const url = hit.trackViewUrl.replace(/[?&]uo=\d+/, "");
  return {
    platforms: [{ platform: "macos", filename: "Mac App Store", size: 0, url }],
    at: hit.currentVersionReleaseDate ? Date.parse(hit.currentVersionReleaseDate) : undefined,
  };
}

async function publish(appName: string, version: string, opts: { source?: Source; at?: number; dry: boolean }) {
  const app = target(appName);
  const notes = readNotes(appName, version);
  if (!notes) throw new Error(`${releasedPath(TARGETS[appName]?.notesApp ?? appName, version)} is missing (bun run release:prepare)`);
  let got: { platforms: Platform[]; at?: number };
  try {
    got = await filesAndDate(app, version, opts.source ?? app.source);
  } catch (e) {
    // A dry run before the files are up (publish-direct.sh --dry-run) still shows the row.
    if (!opts.dry) throw e;
    console.error(`dry run: ${(e as Error).message}; showing the row without files`);
    got = { platforms: [] };
  }
  const statement = releaseSql({
    slug: app.consoleSlug,
    version,
    notes,
    dl: app.dl,
    platforms: got.platforms,
    releasedAt: opts.at ?? got.at ?? Date.now(),
  });
  if (opts.dry) {
    console.log(`dry run: would record ${app.consoleSlug}@${version} in the console:\n${statement}`);
    return;
  }
  const tmp = mkdtempSync(join(tmpdir(), "console-release-"));
  try {
    writeFileSync(join(tmp, "release.sql"), statement);
    writeFileSync(
      join(tmp, "wrangler.toml"),
      `name = "console-release"\naccount_id = "${ACCOUNT_ID}"\ncompatibility_date = "2024-01-01"\n\n[[d1_databases]]\nbinding = "DB"\ndatabase_name = "${CONSOLE_DB.name}"\ndatabase_id = "${CONSOLE_DB.id}"\n`,
    );
    const wrangler = (process.env.WRANGLER ?? "npx --yes wrangler").split(" ");
    execFileSync(wrangler[0]!, [...wrangler.slice(1), "d1", "execute", CONSOLE_DB.name, "--remote", "--file", join(tmp, "release.sql"), "-c", join(tmp, "wrangler.toml")], {
      env: { ...process.env, CLOUDFLARE_ACCOUNT_ID: process.env.CLOUDFLARE_ACCOUNT_ID ?? ACCOUNT_ID },
      stdio: ["ignore", "ignore", "inherit"],
    });
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
  console.log(`recorded ${app.product} ${version} in the console (${got.platforms.map((p) => p.platform).join(", ")})`);
}

if (import.meta.main) {
  const [cmd, app, version, ...rest] = process.argv.slice(2);
  const flag = (name: string) => {
    const i = rest.indexOf(name);
    return i >= 0 ? rest[i + 1] : undefined;
  };
  try {
    if (!app || !version || !/^\d+\.\d+\.\d+$/.test(version)) throw new Error("usage: see the top of scripts/release/console.ts");
    if (cmd === "notes") {
      const n = readNotes(app, version);
      if (!n) throw new Error(`no released notes for ${app} ${version}`);
      console.log(rest.includes("--plain") ? plainNotes(n) : n);
    } else if (cmd === "publish") {
      const source = flag("--source") as Source | undefined;
      if (source && !["dl", "github", "appstore"].includes(source)) throw new Error("--source must be dl, github or appstore");
      const iso = flag("--released-at");
      await publish(app, version, { source, at: iso ? Date.parse(iso) : undefined, dry: rest.includes("--dry-run") });
    } else {
      throw new Error("usage: see the top of scripts/release/console.ts");
    }
  } catch (e) {
    console.error((e as Error).message);
    process.exit(1);
  }
}
