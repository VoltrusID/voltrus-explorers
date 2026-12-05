// CI gate: the PR's release notes (changes/) are present and complete.
//
//   bun run changes:check [base]     # base defaults to origin/main
//
// Rules live in check.ts; the format is documented in changes/README.md.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { type ChangedFile, checkChanges } from "./check.ts";

const root = resolve(import.meta.dirname, "../..");
const base = process.argv[2] ?? "origin/main";
const git = (...args: string[]) => execFileSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: 64 << 20 });

const mergeBase = git("merge-base", base, "HEAD").trim();
// Committed changes since the fork point plus anything uncommitted, so the
// check gives the same answer locally before a commit as in CI.
const lines = [
  ...git("diff", "--name-status", "--no-renames", mergeBase).split("\n"),
  ...git("ls-files", "--others", "--exclude-standard")
    .split("\n")
    .map((p) => (p ? `A\t${p}` : "")),
];
const byPath = new Map<string, ChangedFile>();
for (const line of lines) {
  const [status, path] = line.split("\t");
  if (!status || !path) continue;
  const s = status[0] === "A" || status[0] === "D" ? status[0] : "M";
  byPath.set(path, { status: s, path });
}

const readHead = (p: string) => {
  const full = join(root, p);
  return existsSync(full) ? readFileSync(full, "utf8") : null;
};
const readBase = (p: string) => {
  try {
    return execFileSync("git", ["show", `${mergeBase}:${p}`], {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
  } catch {
    return null;
  }
};

const { notes, errors } = checkChanges([...byPath.values()], readHead, readBase);
if (errors.length) {
  for (const e of errors) {
    console.error(process.env.GITHUB_ACTIONS ? `::error::${e.replaceAll("\n", "%0A")}` : `✗ ${e}\n`);
  }
  process.exit(1);
}
console.log(
  notes.length
    ? `release notes OK: ${notes.map((n) => `${n.file} (${n.app} ${n.type})`).join(", ")}`
    : "no app changes; no release note needed",
);
