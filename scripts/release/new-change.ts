// Scaffolds a release note for the current branch.
//
//   bun run change <app> <breaking|feat|fix|internal>
//
// Writes changes/<branch>.md (or <branch>-2.md, …) for you to fill in.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { APP_NAMES } from "./apps.ts";
import { NOTES_DIR, TYPES, type ChangeType } from "./notes.ts";

const root = resolve(import.meta.dirname, "../..");
const [app, type] = process.argv.slice(2) as [string?, ChangeType?];
if (!app || !APP_NAMES.includes(app) || !type || !TYPES.includes(type)) {
  console.error(`usage: bun run change <app> <${TYPES.join("|")}>\n  apps: ${APP_NAMES.join(", ")}`);
  process.exit(1);
}

const branch = execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
const slug =
  `${app}-${branch.replace(/^(feat|fix|chore|refactor|docs|test)\//, "")}`
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "") || app;

mkdirSync(join(root, NOTES_DIR), { recursive: true });
let name = `${slug}.md`;
for (let i = 2; existsSync(join(root, NOTES_DIR, name)); i++) name = `${slug}-${i}.md`;
const file = join(NOTES_DIR, name);

const body =
  type === "internal"
    ? `---\napp: ${app}\ntype: internal\n---\n`
    : `---\napp: ${app}\ntype: ${type}\n---\n\nTODO what changed for the people using ${app}, in plain English.\n`;
writeFileSync(join(root, file), body);
console.log(`wrote ${file}`);
