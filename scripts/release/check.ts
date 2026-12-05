// The rules a PR's release notes must satisfy (changes/README.md). Pure: the
// CI entry point (check-changes.ts) feeds it the PR's changed files.
import { APPS, appOfPath, readVersion, versionFile } from "./apps.ts";
import { isNoteFile, type Note, parseNote, releasedFileOf, releasedPath } from "./notes.ts";

export interface ChangedFile {
  status: "A" | "M" | "D";
  path: string;
}

/** True for files that end up in a shipped app (tests, docs and marketing excluded). */
export function isShippedSource(path: string): boolean {
  const inApp = appOfPath(path) !== null;
  const inShared = /^(crates|packages)\/[^/]+\//.test(path);
  if (!inApp && !inShared) return false;
  if (/\.(md|png|jpe?g|gif|svg|mp4|mov)$/i.test(path)) return false;
  if (/(\.test|\.spec)\.[cm]?[jt]sx?$/.test(path) || /\/(tests?|__tests__|docs|marketing|screenshots)\//.test(path)) {
    return false;
  }
  return true;
}

export function checkChanges(
  changed: ChangedFile[],
  readHead: (path: string) => string | null,
  readBase: (path: string) => string | null,
): { notes: Note[]; errors: string[] } {
  const errors: string[] = [];
  const notes: Note[] = [];
  const live = changed.filter((f) => f.status !== "D");

  for (const f of live) {
    if (!isNoteFile(f.path)) continue;
    const parsed = parseNote(f.path, readHead(f.path) ?? "");
    errors.push(...parsed.errors);
    if (parsed.note) notes.push(parsed.note);
  }

  // Released files: changes/released/<app>/<version>.md, written by prepare.ts.
  const releasedApps = new Set<string>();
  for (const f of live) {
    const r = releasedFileOf(f.path);
    if (!r) continue;
    if (!APPS[r.app]) errors.push(`${f.path}: unknown app "${r.app}"`);
    releasedApps.add(r.app);
    const text = readHead(f.path) ?? "";
    if (!/^### (Breaking changes|Features|Fixes)$/m.test(text) || !/^- \S/m.test(text)) {
      errors.push(`${f.path}: needs ### Features / ### Fixes / ### Breaking changes sections of "- item" lines`);
    }
    if (/\bTODO\b/.test(text)) errors.push(`${f.path}: still contains TODO`);
  }
  for (const f of changed.filter((c) => c.status === "D" && releasedFileOf(c.path))) {
    errors.push(`${f.path}: released notes are never deleted (the console shows them); edit the file instead`);
  }

  // Pending notes leave only when a release of their app consumes them.
  for (const f of changed.filter((c) => c.status === "D" && isNoteFile(c.path))) {
    const app = /^app:\s*(\S+)/m.exec(readBase(f.path) ?? "")?.[1];
    if (!app || !releasedApps.has(app)) {
      errors.push(
        `${f.path}: a release note is only removed by its app's release (bun run release:prepare <app>); edit it instead`,
      );
    }
  }

  // App changes bring a note for that app; shared crate/package changes bring any note.
  const shipped = changed.filter((f) => isShippedSource(f.path));
  const noted = new Set(notes.map((n) => n.app));
  const byApp = new Map<string, string[]>();
  for (const f of shipped) {
    const app = appOfPath(f.path);
    if (app) byApp.set(app, [...(byApp.get(app) ?? []), f.path]);
  }
  for (const [app, paths] of byApp) {
    if (noted.has(app) || releasedApps.has(app)) continue;
    errors.push(
      [
        `This PR changes ${APPS[app]!.product} but adds no release note for it.`,
        `  Changed: ${paths.slice(0, 3).join(", ")}${paths.length > 3 ? ", …" : ""}`,
        `  Add one with: bun run change ${app} <breaking|feat|fix|internal>   (internal: nothing users notice)`,
      ].join("\n"),
    );
  }
  const shared = shipped.filter((f) => !appOfPath(f.path));
  if (shared.length && !notes.length && !releasedApps.size) {
    errors.push(
      [
        "This PR changes shared crates or packages but adds no release note.",
        `  Changed: ${shared.slice(0, 3).map((f) => f.path).join(", ")}${shared.length > 3 ? ", …" : ""}`,
        "  Add one per app whose users notice it, or one `internal` note: bun run change <app> <type>",
      ].join("\n"),
    );
  }

  // A version bump ships the notes for that version.
  for (const app of Object.keys(APPS)) {
    const file = versionFile(app);
    if (!live.some((f) => f.path === file)) continue;
    const before = readBase(file);
    const after = readHead(file);
    const from = before ? readVersion(file, before) : null;
    const to = after ? readVersion(file, after) : null;
    if (!to || to === from) continue;
    if (readHead(releasedPath(app, to)) === null) {
      errors.push(
        [
          `${APPS[app]!.product} goes to ${to} but ${releasedPath(app, to)} is missing.`,
          `  Run: bun run release:prepare ${app}   (turns the pending notes into that file)`,
        ].join("\n"),
      );
    }
  }

  return { notes, errors };
}
