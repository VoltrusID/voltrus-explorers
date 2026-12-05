import { describe, expect, it } from "bun:test";
import { appOfPath, readVersion } from "./apps.ts";
import { checkChanges, isShippedSource, type ChangedFile } from "./check.ts";
import { dlPlatforms, githubPlatforms, releaseSql } from "./console.ts";
import { noteItems, parseNote, plainNotes, renderRelease, type Note } from "./notes.ts";

const note = (app: string, type: string, text = "") => `---\napp: ${app}\ntype: ${type}\n---\n\n${text}\n`;

describe("notes", () => {
  it("parses a note and reports what is wrong", () => {
    expect(parseNote("changes/a.md", note("can-explorer", "feat", "DBC import.")).note).toEqual({
      file: "changes/a.md",
      app: "can-explorer",
      type: "feat",
      text: "DBC import.",
    });
    expect(parseNote("changes/a.md", note("can-explorer", "internal")).errors).toEqual([]);
    const bad = parseNote("changes/b.md", "---\napp: nope\ntype: wow\nextra: 1\n---\nTODO\n").errors.join("\n");
    expect(bad).toContain('unknown field "extra"');
    expect(bad).toContain("app must be one of");
    expect(bad).toContain("type must be one of");
    expect(bad).toContain("TODO");
    expect(parseNote("changes/c.md", note("s7-explorer", "fix")).errors[0]).toContain("needs the release note text");
    expect(parseNote("changes/d.md", note("s7-explorer", "fix", "### Fixes\n- x")).errors[0]).toContain("no headings");
    expect(parseNote("changes/e.md", "no frontmatter").errors[0]).toContain("frontmatter");
  });

  it("turns notes into the console's sections, internal ones left out", () => {
    const n = (type: Note["type"], text: string): Note => ({ file: "", app: "s7-explorer", type, text });
    expect(
      renderRelease([
        n("fix", "Reads no longer time out."),
        n("feat", "- Timers and counters\n- CSV import"),
        n("internal", ""),
        n("breaking", "Needs macOS 13."),
        n("feat", "CSV import"),
      ]),
    ).toBe(
      "### Breaking changes\n- Needs macOS 13.\n\n### Features\n- Timers and counters\n- CSV import\n\n### Fixes\n- Reads no longer time out.\n",
    );
    expect(renderRelease([n("internal", "")])).toBeNull();
    expect(noteItems("One line\nwrapped")).toEqual(["One line wrapped"]);
    expect(plainNotes("### Features\n- A\n\n### Fixes\n- B\n")).toBe("- A\n- B");
  });
});

describe("apps", () => {
  it("reads versions and maps paths to apps", () => {
    expect(readVersion("x/tauri.conf.json", '{"version":"1.2.0"}')).toBe("1.2.0");
    expect(readVersion("Cargo.toml", '[workspace]\nmembers=[]\n\n[workspace.package]\nversion = "1.1.0"\n')).toBe("1.1.0");
    expect(appOfPath("apps/serial-monitor/src/App.tsx")).toBe("serial-monitor");
    expect(appOfPath("apps/oee-edge/src/main.rs")).toBeNull();
    expect(isShippedSource("apps/can-explorer/src/App.tsx")).toBe(true);
    expect(isShippedSource("apps/can-explorer/src/App.test.ts")).toBe(false);
    expect(isShippedSource("apps/can-explorer/README.md")).toBe(false);
    expect(isShippedSource("crates/mt-can/src/lib.rs")).toBe(true);
    expect(isShippedSource("docs/release.md")).toBe(false);
  });
});

describe("CI check", () => {
  const tauri = (v: string) => JSON.stringify({ version: v });
  const run = (changed: ChangedFile[], head: Record<string, string>, base: Record<string, string> = {}) =>
    checkChanges(changed, (p) => head[p] ?? null, (p) => base[p] ?? null).errors;

  it("asks an app change for a note for that app", () => {
    const changed: ChangedFile[] = [{ status: "M", path: "apps/can-explorer/src/App.tsx" }];
    expect(run(changed, {})[0]).toContain("CAN Explorer but adds no release note");
    const other = [...changed, { status: "A" as const, path: "changes/x.md" }];
    expect(run(other, { "changes/x.md": note("s7-explorer", "fix", "x") })[0]).toContain("CAN Explorer");
    expect(run(other, { "changes/x.md": note("can-explorer", "internal") })).toEqual([]);
  });

  it("asks a shared crate change for any note", () => {
    const changed: ChangedFile[] = [{ status: "M", path: "crates/mt-can/src/lib.rs" }];
    expect(run(changed, {})[0]).toContain("shared crates");
    expect(run([...changed, { status: "A", path: "changes/y.md" }], { "changes/y.md": note("can-explorer", "fix", "y") })).toEqual(
      [],
    );
  });

  it("needs the released notes when the version goes up", () => {
    const vf = "apps/can-explorer/src-tauri/tauri.conf.json";
    const changed: ChangedFile[] = [{ status: "M", path: vf }];
    expect(run(changed, { [vf]: tauri("1.3.0") }, { [vf]: tauri("1.2.0") }).join("\n")).toContain(
      "changes/released/can-explorer/1.3.0.md is missing",
    );
    const rel = "changes/released/can-explorer/1.3.0.md";
    expect(
      run(
        [...changed, { status: "A", path: rel }, { status: "D", path: "changes/x.md" }],
        { [vf]: tauri("1.3.0"), [rel]: "### Fixes\n- Something\n" },
        { [vf]: tauri("1.2.0"), "changes/x.md": note("can-explorer", "fix", "Something") },
      ),
    ).toEqual([]);
    // Same version (another field changed): a note, but no released file.
    const same = run(changed, { [vf]: tauri("1.2.0") }, { [vf]: tauri("1.2.0") }).join("\n");
    expect(same).toContain("adds no release note");
    expect(same).not.toContain("is missing");
  });

  it("keeps notes unless their app's release consumes them", () => {
    expect(
      run([{ status: "D", path: "changes/x.md" }], {}, { "changes/x.md": note("can-explorer", "fix", "x") })[0],
    ).toContain("only removed by its app's release");
    expect(run([{ status: "D", path: "changes/released/s7-explorer/1.4.0.md" }], {})[0]).toContain("never deleted");
    expect(run([{ status: "A", path: "changes/released/s7-explorer/1.5.0.md" }], { "changes/released/s7-explorer/1.5.0.md": "hi" })[0]).toContain(
      "needs ### Features",
    );
  });
});

describe("console row", () => {
  it("upserts by app and version and keeps the first date", () => {
    const s = releaseSql({
      slug: "serial-terminal",
      version: "1.6.1",
      notes: "### Fixes\n- Don't break",
      dl: "https://dl-serial-monitor.voltrus.id",
      platforms: [{ platform: "darwin-aarch64", filename: "a.dmg", size: 1 }],
      releasedAt: 1700000000000,
    });
    expect(s).toContain("'serial-terminal@1.6.1', 'serial-terminal', '1.6.1', 1006001, '### Fixes\n- Don''t break'");
    expect(s).toContain("ON CONFLICT (app_slug, version) DO UPDATE SET notes_md");
    expect(s).not.toContain("released_at = excluded");
  });

  it("reads the files of a version from the dl worker and GitHub", () => {
    const downloads = {
      files: {
        "darwin-aarch64": { filename: "A-1.2.0.dmg", size: 5, version: "1.2.0" },
        "darwin-aarch64-update": { filename: "A.tar.gz", size: 4, version: "1.2.0" },
        "linux-x86_64": { filename: "old", size: 3, version: "1.1.0" },
      },
    };
    expect(dlPlatforms(downloads, "1.2.0")).toEqual([{ platform: "darwin-aarch64", filename: "A-1.2.0.dmg", size: 5 }]);
    expect(
      githubPlatforms([
        { name: "ModbusPoll-1.4.0-universal.dmg", size: 9, url: "https://g/a.dmg" },
        { name: "Modbus-Poll-1.3.6-windows-arm64-setup.exe", size: 8, url: "https://g/b.exe" },
        { name: "Modbus-Poll-1.3.6-windows-x64-portable.zip", size: 7, url: "https://g/c.zip" },
        { name: "SHA256SUMS.txt", size: 1, url: "https://g/s" },
      ]).map((p) => p.platform),
    ).toEqual(["macos-universal", "windows-aarch64", "windows-x86_64-portable"]);
  });
});
