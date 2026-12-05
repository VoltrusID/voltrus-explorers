// Release notes: one file per change under changes/, written in the PR that
// makes the change; a release turns an app's pending notes into
// changes/released/<app>/<version>.md. Format and rules: changes/README.md.
import { APP_NAMES } from "./apps.ts";

export const TYPES = ["breaking", "feat", "fix", "internal"] as const;
export type ChangeType = (typeof TYPES)[number];

export const NOTES_DIR = "changes";
export const RELEASED_DIR = "changes/released";

export interface Note {
  /** Path relative to the repo root, e.g. changes/can-explorer-dbc.md */
  file: string;
  app: string;
  type: ChangeType;
  /** The note in English, markdown (a sentence or a short bullet list). */
  text: string;
}

/** A pending note: changes/<name>.md, not the README, not under released/. */
export function isNoteFile(path: string): boolean {
  return (
    path.startsWith(`${NOTES_DIR}/`) &&
    path.endsWith(".md") &&
    !path.slice(NOTES_DIR.length + 1).includes("/") &&
    path !== `${NOTES_DIR}/README.md`
  );
}

/** changes/released/<app>/<version>.md → { app, version }, else null. */
export function releasedFileOf(path: string): { app: string; version: string } | null {
  const m = /^changes\/released\/([^/]+)\/(\d+\.\d+\.\d+)\.md$/.exec(path);
  return m ? { app: m[1]!, version: m[2]! } : null;
}

export const releasedPath = (app: string, version: string) => `${RELEASED_DIR}/${app}/${version}.md`;

const PLACEHOLDER = /\bTODO\b/;

/** Parses a pending note. Returns the note, or the problems with it. */
export function parseNote(file: string, source: string): { note?: Note; errors: string[] } {
  const errors: string[] = [];
  const match = /^---\n([\s\S]*?)\n---\n?([\s\S]*)$/.exec(source.replace(/\r\n/g, "\n"));
  if (!match) return { errors: [`${file}: must start with a --- frontmatter block ---`] };
  const [, head = "", body = ""] = match;

  const fields: Record<string, string> = {};
  for (const line of head.split("\n")) {
    if (!line.trim() || line.trim().startsWith("#")) continue;
    const kv = /^([a-z]+):\s*(.*?)\s*(?:#.*)?$/.exec(line);
    if (!kv) {
      errors.push(`${file}: cannot read frontmatter line "${line}"`);
      continue;
    }
    fields[kv[1]!] = kv[2]!.replace(/^["']|["']$/g, "");
  }
  for (const key of Object.keys(fields)) {
    if (key !== "app" && key !== "type") errors.push(`${file}: unknown field "${key}" (allowed: app, type)`);
  }
  const app = fields.app ?? "";
  if (!APP_NAMES.includes(app)) {
    errors.push(`${file}: app must be one of ${APP_NAMES.join(", ")} (got "${app}")`);
  }
  const type = fields.type as ChangeType;
  if (!TYPES.includes(type)) {
    errors.push(`${file}: type must be one of ${TYPES.join(", ")} (got "${fields.type ?? ""}")`);
  }
  const text = body.trim();
  if (type !== "internal" && TYPES.includes(type) && !text) {
    errors.push(`${file}: needs the release note text (English) after the frontmatter`);
  }
  if (PLACEHOLDER.test(text)) errors.push(`${file}: the note still contains TODO`);
  if (/^#{1,6}\s/m.test(text)) {
    errors.push(`${file}: no headings in a note; the release adds the Features / Fixes headings`);
  }
  if (errors.length) return { errors };
  return { note: { file, app, type, text }, errors };
}

/** A note's text as bullet items: its own "- " bullets, else the whole text as one item. */
export function noteItems(text: string): string[] {
  const lines = text.split("\n").map((l) => l.trim()).filter(Boolean);
  const bullets = lines.filter((l) => /^[-*+]\s+/.test(l));
  if (bullets.length && bullets.length === lines.length) {
    return bullets.map((l) => l.replace(/^[-*+]\s+/, ""));
  }
  return [lines.join(" ")];
}

const SECTIONS: [string, ChangeType][] = [
  ["Breaking changes", "breaking"],
  ["Features", "feat"],
  ["Fixes", "fix"],
];

/**
 * The release notes for the console ('### Features' / '### Fixes' /
 * '### Breaking changes' sections of '- item' lines). Internal notes are left
 * out; null when nothing user-facing is left.
 */
export function renderRelease(notes: Note[]): string | null {
  const out: string[] = [];
  for (const [title, type] of SECTIONS) {
    const items = [...new Set(notes.filter((n) => n.type === type).flatMap((n) => noteItems(n.text)))];
    if (items.length) out.push(`### ${title}`, ...items.map((i) => `- ${i}`), "");
  }
  return out.length ? out.join("\n").trimEnd() + "\n" : null;
}

/** The same notes as plain lines for the app's own "What's new" (the dl worker's release description). */
export function plainNotes(md: string): string {
  return md
    .split("\n")
    .filter((l) => l.trim() && !/^#{1,6}\s/.test(l))
    .join("\n")
    .trim();
}
