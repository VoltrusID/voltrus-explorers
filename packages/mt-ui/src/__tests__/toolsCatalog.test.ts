import { describe, expect, test } from "bun:test";
import {
  EXPLORERS,
  HINTS_KEY,
  dismissHint,
  footerText,
  getToolsUrl,
  handoffLink,
  hintVisible,
  readHintState,
  showsPlans,
  writeHintState,
  type ExplorerApp,
} from "../toolsCatalog";

function memoryStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    map,
  };
}

function query(link: string): Record<string, string> {
  const q = link.split("?")[1] ?? "";
  return Object.fromEntries(q.split("&").map((p) => p.split("=").map(decodeURIComponent) as [string, string]));
}

describe("hint dismissal", () => {
  test("a dismissed hint stays dismissed across launches", () => {
    const storage = memoryStorage();
    let state = readHintState(storage);
    expect(hintVisible(state, "modbus-feeds")).toBe(true);
    state = dismissHint(state, "modbus-feeds");
    writeHintState(state, storage);
    const next = readHintState(storage);
    expect(hintVisible(next, "modbus-feeds")).toBe(false);
    expect(hintVisible(next, "mqtt-device")).toBe(true);
  });

  test("turning tips off hides every hint", () => {
    const storage = memoryStorage();
    writeHintState({ dismissed: [], off: true }, storage);
    expect(hintVisible(readHintState(storage), "anything")).toBe(false);
  });

  test("dismissing twice keeps one entry", () => {
    const s = dismissHint(dismissHint({ dismissed: [], off: false }, "a"), "a");
    expect(s.dismissed).toEqual(["a"]);
  });

  test("garbage in storage reads as nothing dismissed", () => {
    const storage = memoryStorage();
    storage.map.set(HINTS_KEY, "{not json");
    expect(readHintState(storage)).toEqual({ dismissed: [], off: false });
    storage.map.set(HINTS_KEY, JSON.stringify({ dismissed: [1, "x"], off: "yes" }));
    expect(readHintState(storage)).toEqual({ dismissed: ["x"], off: false });
  });
});

describe("App Store build gating", () => {
  const apps = Object.keys(EXPLORERS) as ExplorerApp[];

  test("App Store builds link only to the App Store, never to voltrus.id", () => {
    expect(getToolsUrl({ channel: "app_store", os: "macos" }, "modbus-poll", "panel")).toBe(
      "macappstore://apps.apple.com/app/id6827042077",
    );
    expect(getToolsUrl({ channel: "app_store", os: "ios" }, "modbus-poll", "panel")).toBe(
      "https://apps.apple.com/app/id6827042077",
    );
  });

  test("App Store builds show no plans, prices or purchase words", () => {
    expect(showsPlans("app_store")).toBe(false);
    for (const app of apps) {
      for (const os of ["macos", "ios"] as const) {
        const text = footerText({ channel: "app_store", os }, app);
        expect(text).not.toMatch(/\$|€|price|buy|subscri|trial|Pro\b|Team\b|plan|voltrus\.id|checkout|purchase/i);
      }
    }
  });

  test("Microsoft Store builds show no plans, prices or purchase words", () => {
    expect(showsPlans("ms_store")).toBe(false);
    for (const app of apps) {
      const text = footerText({ channel: "ms_store", os: "windows" }, app);
      expect(text).not.toMatch(/\$|€|price|buy|subscri|trial|Pro\b|Team\b|plan|checkout|purchase/i);
    }
  });

  test("capability copy never names a price or a purchase", () => {
    for (const app of apps) {
      for (const cap of EXPLORERS[app].capabilities) {
        expect(`${cap.title} ${cap.body}`).not.toMatch(/\$|€|price|buy|subscri|trial|checkout|purchase|voltrus\.id/i);
      }
      expect(EXPLORERS[app].hint.text).not.toMatch(/\$|price|buy|subscri|trial|checkout|purchase/i);
    }
  });

  test("direct builds link to the Tools page with UTM parameters", () => {
    const url = new URL(getToolsUrl({ channel: "direct", os: "macos" }, "mqtt-explorer", "hint"));
    expect(url.origin + url.pathname).toBe("https://voltrus.id/voltrus-tools/");
    expect(Object.fromEntries(url.searchParams)).toEqual({
      utm_source: "mqtt-explorer",
      utm_medium: "in-app",
      utm_campaign: "tools-upsell",
      utm_content: "hint",
    });
    expect(showsPlans("direct")).toBe(true);
  });

  test("every app lists 3 to 5 capabilities and one hint", () => {
    for (const app of apps) {
      const e = EXPLORERS[app];
      expect(e.capabilities.length).toBeGreaterThanOrEqual(3);
      expect(e.capabilities.length).toBeLessThanOrEqual(5);
      expect(e.hint.id).toMatch(/^[a-z0-9-]+$/);
    }
    expect(apps.length).toBe(16);
  });

  test("unreleased capabilities carry no plan badge text", () => {
    for (const app of apps) {
      for (const cap of EXPLORERS[app].capabilities) {
        if (cap.status === "coming") expect(cap.plan).toBeUndefined();
      }
    }
  });
});

describe("handoff link", () => {
  test("carries the connection's address", () => {
    const link = handoffLink("modbus-poll", { kind: "modbus-tcp", name: "Boiler 1", host: "10.0.0.5", port: 1502, unit: 3 });
    expect(link.startsWith("voltrus-voltrus-tools://open?")).toBe(true);
    expect(query(link)).toEqual({ v: "1", from: "modbus-poll", kind: "modbus-tcp", name: "Boiler 1", host: "10.0.0.5", port: "1502", unit: "3" });
    expect(link).not.toMatch(/\s/);
  });

  test("never carries secrets or unknown fields", () => {
    const handoff = { kind: "mqtt", host: "broker", tls: true, topic: "plant/#", password: "hunter2", username: "u" };
    const link = handoffLink("mqtt-explorer", handoff as never);
    expect(query(link)).toEqual({ v: "1", from: "mqtt-explorer", kind: "mqtt", host: "broker", tls: "1", topic: "plant/#" });
    expect(link).not.toContain("hunter2");
  });

  test("encodes serial paths and skips empty values", () => {
    const link = handoffLink("serial-monitor", { kind: "modbus-rtu", serial: "/dev/tty.usbserial-1", baud: 19200, parity: "E", unit: undefined });
    expect(query(link)).toEqual({ v: "1", from: "serial-monitor", kind: "modbus-rtu", serial: "/dev/tty.usbserial-1", baud: "19200", parity: "E" });
    expect(link).toContain("%2Fdev%2Ftty.usbserial-1");
  });

  test("apps whose protocol Tools lacks only open the app", () => {
    expect(handoffLink("ethercat-explorer", { kind: "can" })).toBe("voltrus-voltrus-tools://open?v=1&from=ethercat-explorer");
    expect(handoffLink("modbus-poll", null)).toBe("voltrus-voltrus-tools://open?v=1&from=modbus-poll");
  });

  test("names are cut to 64 characters", () => {
    const link = handoffLink("s7-explorer", { kind: "s7", host: "a", name: "x".repeat(100) });
    expect(query(link).name.length).toBe(64);
  });
});
