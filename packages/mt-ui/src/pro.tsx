import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Check, ExternalLink, KeyRound, Sparkles } from "lucide-react";
import { appAccountToken } from "./accountToken";
import { openExternal } from "./links";
import { Badge, Button, Callout, Dialog, Field } from "./primitives";

/** Mirrors `mt_store::StoreStatus`. */
export interface StoreStatus {
  /** Pro is sold in this build (App Store build; the Windows licence-key build too). */
  store: boolean;
  pro: boolean;
  reason: "build" | "grandfathered" | "paid" | "purchased" | "key" | "none";
  price: string | null;
  /** Pro is unlocked by entering a licence key (`store_activate`) instead of a store purchase. */
  activation?: boolean;
  /** Where to buy a key, for builds with `activation`. */
  buy_url?: string | null;
}

interface ProContextValue {
  /** The last status this device had until the backend answers (`null` on a first launch: Pro stays locked meanwhile). */
  status: StoreStatus | null;
  pro: boolean;
  /**
   * True when Pro is unlocked; otherwise opens the upsell for `feature` and returns false. `limit` names a free-tier
   * count limit for the daily ping (`values`, `tags`, `profiles`...); without it the feature text is used.
   */
  requirePro: (feature: string, limit?: string) => boolean;
  openUpsell: (feature?: string, limit?: string) => void;
  /** Counts one hit of a free limit for the daily ping (free users only). */
  noteLimit: (limit: string) => void;
  /** Replaces the status after a command that returned a new one (for example removing a licence key). */
  applyStatus: (status: StoreStatus) => void;
}

const ProContext = createContext<ProContextValue | null>(null);

/** Event the backend sends when the status changes on its own (mt-store `STATUS_EVENT`). */
const STATUS_EVENT = "store-status";
const CACHE_KEY = "mt-store-status";

/** Reports a free-limit hit to mt-store for the daily ping; does nothing in source builds. Never throws. */
export function reportLimitHit(limit: string) {
  try {
    invoke("usage_limit_hit", { limit }).catch(() => { /* no backend (tests, a browser preview) */ });
  } catch {
    // no Tauri bridge
  }
}

function isStatus(v: unknown): v is StoreStatus {
  if (!v || typeof v !== "object") return false;
  const s = v as Record<string, unknown>;
  return typeof s.store === "boolean" && typeof s.pro === "boolean" && typeof s.reason === "string";
}

/**
 * The last status the backend gave, so the first frames of a launch show what this device had (a licensed user does not
 * see Pro locked while the backend answers). The backend's answer replaces it a moment later.
 */
export function readCachedStatus(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): StoreStatus | null {
  try {
    const v: unknown = JSON.parse(storage?.getItem(CACHE_KEY) ?? "null");
    return isStatus(v) ? v : null;
  } catch {
    return null;
  }
}

export function writeCachedStatus(status: StoreStatus, storage: Pick<Storage, "setItem"> | undefined = globalThis.localStorage) {
  try {
    storage?.setItem(CACHE_KEY, JSON.stringify(status));
  } catch {
    // Storage full or unavailable: the next launch just waits for the backend.
  }
}

export function useProStatus(): ProContextValue {
  const ctx = useContext(ProContext);
  if (!ctx) throw new Error("useProStatus must be used inside <ProProvider>");
  return ctx;
}

export interface ProProviderProps {
  appName: string;
  /** What Pro unlocks, one line each, shown in the upsell. */
  features: string[];
  children: ReactNode;
}

export function ProProvider({ appName, features, children }: ProProviderProps) {
  const [status, setStatusState] = useState<StoreStatus | null>(readCachedStatus);
  const setStatus = useCallback((next: StoreStatus) => {
    setStatusState(next);
    writeCachedStatus(next);
  }, []);
  const [upsell, setUpsell] = useState<{ feature?: string } | null>(null);
  const [busy, setBusy] = useState<"purchase" | "restore" | "activate" | null>(null);
  const [keyInput, setKeyInput] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const device = typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent) ? "Mac" : "PC";

  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | null = null;
    // The status answers from the stored activation without waiting for the licence server; the server check of a
    // launch runs in the background and sends `store-status` only if it took Pro away. Listen first, so that event
    // cannot come before the listener.
    listen<StoreStatus>(STATUS_EVENT, (e) => { if (live) setStatus(e.payload); })
      .then((un) => { if (live) unlisten = un; else un(); })
      .catch(() => { /* no event bridge (tests, a browser preview) */ })
      .then(() => invoke<StoreStatus>("store_status"))
      .then((s) => { if (live) setStatus(s); })
      .catch((e) => {
        if (!live) return;
        setError(String(e));
        // Keep a status this device already had (the last answer is the offline truth); without one, stay on the
        // free tier (store build whose StoreKit query failed: purchase/restore still work).
        setStatusState((prev) => prev ?? { store: true, pro: false, reason: "none", price: null });
      });
    return () => {
      live = false;
      unlisten?.();
    };
  }, [setStatus]);
  const pro = status?.pro ?? false;

  const noteLimit = useCallback((limit: string) => {
    if (!pro) reportLimitHit(limit);
  }, [pro]);

  const openUpsell = useCallback((feature?: string, limit?: string) => {
    setError(null);
    setNotice(null);
    setUpsell({ feature });
    if (limit ?? feature) noteLimit((limit ?? feature)!);
  }, [noteLimit]);

  const requirePro = useCallback(
    (feature: string, limit?: string) => {
      if (pro) return true;
      openUpsell(feature, limit);
      return false;
    },
    [pro, openUpsell],
  );

  // The server refuses a second device and tells how to move the licence (see mt-store `key`).
  const canMove = error?.includes("Move licence here") ?? false;
  const [confirmMove, setConfirmMove] = useState(false);

  const activate = async (relocate = false) => {
    setConfirmMove(false);
    setBusy("activate");
    setError(null);
    setNotice(null);
    try {
      const next = await invoke<StoreStatus>("store_activate", relocate ? { key: keyInput, relocate: true } : { key: keyInput });
      setStatus(next);
      if (next.pro) {
        setKeyInput("");
        setUpsell(null);
      } else setNotice("The key was accepted but Pro did not unlock. Restart the app and try again.");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const buy = () => {
    if (status?.buy_url) void openExternal(status.buy_url, "buy").catch((e) => setError(String(e)));
  };

  const run = async (kind: "purchase" | "restore") => {
    setBusy(kind);
    setError(null);
    setNotice(null);
    try {
      const next = await invoke<StoreStatus>(
        kind === "purchase" ? "store_purchase" : "store_restore",
        kind === "purchase" ? { appAccountToken: appAccountToken() } : undefined,
      );
      setStatus(next);
      if (next.pro) setUpsell(null);
      else if (kind === "restore") setNotice("No previous Pro purchase was found for this Apple ID.");
      else setNotice("The purchase did not complete. If it needs approval (Ask to Buy), Pro unlocks once it is approved.");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const value = useMemo(
    () => ({ status, pro, requirePro, openUpsell, noteLimit, applyStatus: setStatus }),
    [status, pro, requirePro, openUpsell, noteLimit, setStatus],
  );

  return (
    <ProContext.Provider value={value}>
      {children}
      <Dialog
        open={upsell !== null}
        onClose={() => busy === null && setUpsell(null)}
        title={`${appName} Pro`}
        width={420}
        footer={
          status?.activation ? (
            <>
              <Button variant="ghost" icon={<ExternalLink size={14} strokeWidth={1.75} />} disabled={busy !== null} onClick={buy}>
                {status.price ? `Buy Pro · ${status.price}` : "Buy Pro"}
              </Button>
              {canMove && (
                <Button
                  variant={confirmMove ? "primary" : "ghost"}
                  disabled={busy !== null || keyInput.trim() === ""}
                  onClick={() => (confirmMove ? void activate(true) : setConfirmMove(true))}
                >
                  {confirmMove ? "Confirm: move here" : "Move licence here"}
                </Button>
              )}
              <Button
                variant="primary"
                icon={<KeyRound size={14} strokeWidth={1.75} />}
                loading={busy === "activate"}
                disabled={busy !== null || keyInput.trim() === ""}
                onClick={() => void activate()}
              >
                Activate
              </Button>
            </>
          ) : (
            <>
              <Button variant="ghost" loading={busy === "restore"} disabled={busy !== null} onClick={() => run("restore")}>
                Restore purchase
              </Button>
              <Button
                variant="primary"
                icon={<Sparkles size={14} strokeWidth={1.75} />}
                loading={busy === "purchase"}
                disabled={busy !== null}
                onClick={() => run("purchase")}
              >
                {status?.price ? `Unlock Pro · ${status.price}` : "Unlock Pro"}
              </Button>
            </>
          )
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12, fontSize: "var(--fs-sm)", color: "var(--text-dim)", lineHeight: 1.5 }}>
          {upsell?.feature && (
            <p style={{ margin: 0, color: "var(--text)" }}>
              <strong>{upsell.feature}</strong> is part of Pro.
            </p>
          )}
          <p style={{ margin: 0 }}>
            {status?.activation
              ? `A one-time purchase${status.price ? ` of ${status.price}` : ""}, no subscription. Buy a licence key, enter it below and Pro unlocks on this ${device}. Activation needs the internet once; after that the app works offline. A key covers one ${device} at a time: you can move it here from another one.`
              : "A one-time purchase. No subscription, no account."}
          </p>
          <ul style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 6 }}>
            {features.map((f) => (
              <li key={f} style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
                <Check size={14} strokeWidth={2} style={{ color: "var(--accent)", flexShrink: 0, marginTop: 3 }} />
                <span>{f}</span>
              </li>
            ))}
          </ul>
          {status?.activation && (
            <Field label="Licence key" hint="Looks like VLT-XXXXX-XXXXX-XXXXX. If you bought Modbus Poll for Mac on voltrus.id, use that VOLTRUS-MODBUS-... key. Keys are on your Licenses page at console.voltrus.id.">
              {(id) => (
                <input
                  id={id}
                  className="vt-input vt-input--mono"
                  placeholder="VLT-XXXXX-XXXXX-XXXXX"
                  value={keyInput}
                  autoComplete="off"
                  spellCheck={false}
                  disabled={busy !== null}
                  onChange={(e) => setKeyInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && keyInput.trim() !== "" && busy === null) void activate();
                  }}
                />
              )}
            </Field>
          )}
          {confirmMove && (
            <Callout tone="info">
              The other device stops having Pro the next time it checks the licence online. A device that stays offline keeps Pro until it does.
            </Callout>
          )}
          {notice && <Callout tone="info">{notice}</Callout>}
          {error && <Callout tone="danger">{error}</Callout>}
        </div>
      </Dialog>
    </ProContext.Provider>
  );
}

/** Small "PRO" marker next to a locked control; renders nothing once Pro is unlocked. */
export function ProBadge() {
  const { pro } = useProStatus();
  if (pro) return null;
  return (
    <Badge tone="accent" aria-label="Pro feature">
      PRO
    </Badge>
  );
}

const noticed = new Set<string>();

/**
 * For limits that apply silently (only the first N items update live): counts one hit per launch while `active`.
 */
export function useLimitNotice(limit: string, active: boolean) {
  const { pro, status } = useProStatus();
  useEffect(() => {
    // Wait for the real status so a Pro user is never counted from the first frames.
    if (!active || pro || !status || noticed.has(limit)) return;
    noticed.add(limit);
    reportLimitHit(limit);
  }, [limit, active, pro, status]);
}

interface PingSetting {
  available: boolean;
  enabled: boolean;
}

/**
 * Opt-out of the anonymous daily "app opened" ping (mt-store `ping`). Shown only in builds that send it.
 */
export function UsagePingToggle() {
  const [setting, setSetting] = useState<PingSetting | null>(null);
  useEffect(() => {
    let live = true;
    invoke<PingSetting>("usage_ping_state").then((s) => { if (live) setSetting(s); }).catch(() => {});
    return () => { live = false; };
  }, []);
  if (!setting?.available) return null;
  const toggle = (enabled: boolean) => {
    setSetting({ ...setting, enabled });
    invoke<PingSetting>("usage_ping_set", { enabled }).then(setSetting).catch(() => {});
  };
  return (
    <label className="vt-check" title="Once a day: app version, platform, a random install id, free or Pro, and how often a free limit was hit. Nothing else. Also off with VOLTRUS_NO_PING=1.">
      <input type="checkbox" checked={setting.enabled} onChange={(e) => toggle(e.target.checked)} />
      Send an anonymous daily usage ping
    </label>
  );
}

/** Pro row for an About dialog: state plus purchase/restore/activate entry point. Hidden in source builds. */
export function ProAboutRow() {
  const { status, openUpsell, applyStatus } = useProStatus();
  const [error, setError] = useState<string | null>(null);
  if (!status?.store && !status?.activation) return null;
  const label =
    status.reason === "purchased" ? "Pro unlocked. Thank you!" :
    status.reason === "key" ? "Pro unlocked with your licence key. Thank you!" :
    status.reason === "grandfathered" || status.reason === "paid" ? "Pro included with your original purchase." :
    "Free version";
  const removeKey = () => {
    setError(null);
    invoke<StoreStatus>("store_deactivate").then(applyStatus).catch((e) => setError(String(e)));
  };
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 12 }}>
        <span style={{ fontSize: "var(--fs-sm)", color: "var(--text-dim)" }}>{label}</span>
        {!status.pro && (
          <Button size="sm" variant="primary" icon={status.activation ? <KeyRound size={14} strokeWidth={1.75} /> : <Sparkles size={14} strokeWidth={1.75} />} onClick={() => openUpsell()}>
            {status.activation ? "Enter key" : "Unlock Pro"}
          </Button>
        )}
        {status.reason === "key" && (
          <Button size="sm" variant="ghost" onClick={removeKey}>
            Remove key
          </Button>
        )}
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      <UsagePingToggle />
    </div>
  );
}
