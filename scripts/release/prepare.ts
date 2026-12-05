// Turns an app's pending release notes into changes/released/<app>/<version>.md
// and removes the notes it used. Run it in the PR that bumps the version.
//
//   bun run release:prepare <app> [--version X.Y.Z] [--dry-run]
//
// The version defaults to the app's version file (tauri.conf.json, or
// Cargo.toml for Voltrus Tools). Refuses when no user-facing note is pending:
// write one with `bun run change <app> <type>` first.
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { APPS, readVersion, versionFile } from "./apps.ts";
import { isNoteFile, NOTES_DIR, parseNote, releasedPath, renderRelease, type Note } from "./notes.ts";

const root = resolve(import.meta.dirname, "../..");
const args = process.argv.slice(2);
const app = args[0];
const dry = args.includes("--dry-run");
const vi = args.indexOf("--version");
if (!app || !APPS[app]) {
  console.error(`usage: bun run release:prepare <app> [--version X.Y.Z] [--dry-run]\n  apps: ${Object.keys(APPS).join(", ")}`);
  process.exit(1);
}
const vf = versionFile(app);
const version = vi >= 0 ? args[vi + 1] : readVersion(vf, readFileSync(join(root, vf), "utf8"));
if (!version || !/^\d+\.\d+\.\d+$/.test(version)) {
  console.error(`no X.Y.Z version (from ${vf} or --version)`);
  process.exit(1);
}
const out = releasedPath(app, version);
if (existsSync(join(root, out))) {
  console.error(`${out} already exists; edit it, or bump the version first`);
  process.exit(1);
}

const pending: Note[] = [];
for (const name of existsSync(join(root, NOTES_DIR)) ? readdirSync(join(root, NOTES_DIR)) : []) {
  const file = `${NOTES_DIR}/${name}`;
  if (!isNoteFile(file)) continue;
  const parsed = parseNote(file, readFileSync(join(root, file), "utf8"));
  if (parsed.errors.length) {
    console.error(parsed.errors.join("\n"));
    process.exit(1);
  }
  if (parsed.note!.app === app) pending.push(parsed.note!);
}
const md = renderRelease(pending);
if (!md) {
  console.error(
    `${APPS[app]!.product} has no pending user-facing note in ${NOTES_DIR}/; add one with: bun run change ${app} <feat|fix|breaking>`,
  );
  process.exit(1);
}

console.log(`${APPS[app]!.product} ${version}\n\n${md}`);
if (dry) {
  console.log(`dry run: would write ${out} and remove ${pending.map((n) => n.file).join(", ")}`);
  process.exit(0);
}
mkdirSync(dirname(join(root, out)), { recursive: true });
writeFileSync(join(root, out), md);
for (const n of pending) rmSync(join(root, n.file));
console.log(`wrote ${out}; removed ${pending.length} note(s). Commit both with the version bump.`);
