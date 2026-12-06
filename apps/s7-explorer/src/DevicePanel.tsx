import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  ConnectionForm,
  DataTable,
  Dialog,
  EmptyState,
  IconButton,
  LogPanel,
  ProBadge,
  StatusBar,
  StatusDot,
  ToolsButton,
  ToolsHint,
  type ToolsHandoff,
  PageTitle,
  Tabs,
  ValueEditor,
  saveTextFile,
  useIsPhone,
  useProStatus,
} from "@mactools/ui";
import { FileDown, LineChart, Minus, Plus, Square, Tags as TagsIcon } from "lucide-react";
import type { ReactNode } from "react";
import { useStore } from "./store";
import { useS7Device, toSpecs } from "./useS7Device";
import { formatS7Value } from "./format";
import type { Device } from "./types";
import { DATA_TYPES, READ_ONLY_TYPES } from "./types";
import DiagnosticsPanel from "./DiagnosticsPanel";
import BlocksPanel from "./BlocksPanel";
import TrendPanel from "./TrendPanel";
import { useTrend } from "./useTrend";
import { FREE_TAG_LIMIT } from "./helpers";
import { ValueLogWriter, valueLogHeader, valueLogRow } from "./valueLog";
import PhoneConnect from "./phone/PhoneConnect";
import PhoneWatch from "./phone/PhoneWatch";
import PhoneBlocks from "./phone/PhoneBlocks";
import PhoneDiagnostics from "./phone/PhoneDiagnostics";
import PhoneTagsSheet from "./phone/PhoneTagsSheet";
import { useSystemScheme } from "./phone/scheme";

type LogDir = "info" | "rx" | "tx" | "error";

interface Props {
  device: Device;
  active: boolean;
  onLog: (dir: LogDir, msg: string) => void;
  /** Phone shell: the saved PLCs as chips for the top of the Connect tab. */
  phoneChips?: ReactNode;
  /** Phone shell: remove this PLC (offered when there is more than one). */
  onRemove?: () => void;
  /** Phone shell: copy the simulator template's points into this PLC (offered while the simulator has a template). */
  onLoadSim?: () => void;
}

export default function DevicePanel({ device, active, onLog, phoneChips, onRemove, onLoadSim }: Props) {
  const s7 = useS7Device(device.id);
  const toolsHandoff: ToolsHandoff = { kind: "s7", name: device.label, host: device.host, port: device.port, rack: device.rack, slot: device.slot };
  const { pro, requirePro } = useProStatus();
  const updateDevice = useStore((st) => st.updateDevice);
  const renameDevice = useStore((st) => st.renameDevice);
  const phone = useIsPhone();
  const scheme = useSystemScheme();
  const phoneTab = useStore((st) => st.phoneTab);
  const setPhoneTab = useStore((st) => st.setPhoneTab);
  const setLive = useStore((st) => st.setLive);
  const [tagsOpen, setTagsOpen] = useState(false);

  const [pollMs, setPollMs] = useState(1000);
  const [mainTab, setMainTab] = useState<"tags" | "diagnostics" | "blocks">("tags");
  const [bottomTab, setBottomTab] = useState<"log" | "trend">("log");
  const [writing, setWriting] = useState<{ address: string; dataType: string; value: string } | null>(null);

  const allTags = device.tags ?? [];
  // Free tier polls the first FREE_TAG_LIMIT tags; the rest stay listed but idle.
  const tags = pro ? allTags : allTags.slice(0, FREE_TAG_LIMIT);
  const log = useStore((st) => st.log);

  // Surface backend errors in the log.
  useEffect(() => {
    if (s7.error) onLog("error", `[${device.label}] ${s7.error}`);
  }, [s7.error, device.label, onLog]);

  // Identifies the polled tags, so edits and imports restart polling even when the count is unchanged.
  const tagSig = JSON.stringify(toSpecs(tags));

  // Start/stop polling on connection + tag changes.
  useEffect(() => {
    if (s7.connected && tags.length > 0) {
      s7.startPolling(toSpecs(tags), pollMs);
      return () => s7.stopPolling();
    }
  }, [s7.connected, tagSig, pollMs, device.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // ── Value logging to CSV (Pro) ──
  const logWriterRef = useRef<ValueLogWriter | null>(null);
  const [logging, setLogging] = useState<{ path: string; rows: number } | null>(null);

  const stopLogging = useCallback(
    async (reason?: string) => {
      const writer = logWriterRef.current;
      if (!writer) return;
      logWriterRef.current = null;
      setLogging(null);
      await writer.close();
      onLog("info", `[${device.label}] Value logging stopped${reason ? ` (${reason})` : ""}: ${writer.rows} rows in ${writer.path}`);
    },
    [device.label, onLog],
  );

  const startLogging = async () => {
    if (!requirePro("Logging values to CSV")) return;
    if (logWriterRef.current || tags.length === 0) return;
    try {
      const path = await saveTextFile(`${device.label}-values.csv`, valueLogHeader(tags) + "\n");
      if (!path) return;
      logWriterRef.current = new ValueLogWriter(path, tagSig, (e) => {
        logWriterRef.current = null;
        setLogging(null);
        onLog("error", `[${device.label}] Value logging stopped, could not write ${path}: ${String(e)}`);
      });
      setLogging({ path, rows: 0 });
      onLog("info", `[${device.label}] Logging ${tags.length} tags to ${path}, one row per poll`);
    } catch (e) {
      onLog("error", `[${device.label}] Could not start value logging: ${String(e)}`);
    }
  };

  // The columns of a log never change, so editing the tag list ends the log.
  useEffect(() => {
    if (logWriterRef.current && logWriterRef.current.signature !== tagSig) void stopLogging("tag list changed");
  }, [tagSig, stopLogging]);

  // One row per completed poll.
  useEffect(() => {
    const writer = logWriterRef.current;
    if (!writer || s7.values.length !== tags.length) return;
    writer.push(valueLogRow(new Date(), s7.values));
    setLogging((cur) => (cur ? { ...cur, rows: writer.rows } : cur));
  }, [s7.values]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => () => { void logWriterRef.current?.close(); }, []);

  // Restart polling when the rate changes.
  useEffect(() => {
    if (s7.connected && tags.length > 0) s7.startPolling(toSpecs(tags), pollMs);
  }, [pollMs]); // eslint-disable-line react-hooks/exhaustive-deps

  const handleConnect = useCallback(
    async (values: Record<string, string | number>) => {
      const config = {
        host: String(values.host),
        port: Number(values.port),
        rack: Number(values.rack),
        slot: Number(values.slot),
      };
      updateDevice(device.id, config);
      onLog("info", `[${device.label}] Connecting to ${config.host}:${config.port} (rack=${config.rack}, slot=${config.slot})…`);
      const ok = await s7.connect(config);
      if (ok) onLog("rx", `[${device.label}] Connected`);
    },
    [device.id, device.label, s7, updateDevice, onLog],
  );

  const handleDisconnect = useCallback(async () => {
    await s7.disconnect();
    onLog("info", `[${device.label}] Disconnected`);
  }, [s7, device.label, onLog]);

  const columns = useMemo(
    () => [
      { key: "name", label: "Name", width: "120px" },
      { key: "address", label: "Address", width: "120px" },
      { key: "type", label: "Type", width: "90px" },
      { key: "value", label: "Value" },
      { key: "trend", label: "Trend", width: "60px" },
    ],
    [],
  );

  const tableData = useMemo(() => {
    if (s7.values.length === tags.length) {
      return tags.map((t, i) => ({
        name: t.name,
        address: t.address,
        type: t.data_type,
        value: formatS7Value(s7.values[i]) + (t.data_type === "Timer" && typeof s7.values[i] === "number" ? " ms" : ""),
      }));
    }
    return tags.map((t) => ({ name: t.name, address: t.address, type: t.data_type, value: "—" }));
  }, [tags, s7.values]);

  const lockedCount = allTags.length - tags.length;

  const { trendSeries, setTrendSeries, trendWindow, setTrendWindow, toggleTrend } = useTrend(tableData);

  // The phone header and tab bar show the active device's state; the panels own it.
  const trendCount = trendSeries.size;
  useEffect(() => {
    if (phone && active) setLive({ connected: s7.connected, latency: s7.latency, pollCount: s7.pollCount, error: s7.error, trendCount });
  }, [phone, active, s7.connected, s7.latency, s7.pollCount, s7.error, trendCount, setLive]);

  const onRowClick = (row: Record<string, unknown>) => {
    if (READ_ONLY_TYPES.includes(String(row.type))) {
      onLog("info", `[${device.label}] ${String(row.address)} is a ${String(row.type).toLowerCase()}. Timers and counters are read-only.`);
      return;
    }
    if (!requirePro("Writing values to the PLC")) return;
    setWriting({
      address: String(row.address ?? ""),
      dataType: String(row.type ?? ""),
      value: row.value === "—" ? "" : String(row.value ?? ""),
    });
  };

  const renderTrendCell = (name: string) => {
    const isActive = trendSeries.has(name);
    return (
      <IconButton
        size="sm"
        pressed={isActive}
        label={isActive ? `Remove ${name} from trend` : `Add ${name} to trend`}
        onClick={(e) => { e.stopPropagation(); if (isActive || requirePro("Live trends")) toggleTrend(name); }}
      >
        {isActive ? <Minus size={14} strokeWidth={1.75} /> : <Plus size={14} strokeWidth={1.75} />}
      </IconButton>
    );
  };

  const logBar = (
    <div style={{ display: "flex", alignItems: "center", gap: 8, padding: "6px 14px", fontSize: "var(--fs-xs)", color: "var(--text-muted)", borderBottom: "1px solid var(--border)" }}>
      {logging ? (
        <>
          <StatusDot tone="success" label="Logging values" />
          <span style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={logging.path}>
            Logging {logging.rows} rows to <span className="mono">{logging.path.split(/[\\/]/).pop()}</span>
          </span>
          <Button size="sm" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void stopLogging()}>Stop logging</Button>
        </>
      ) : (
        <Button
          size="sm"
          icon={<FileDown size={14} strokeWidth={1.75} />}
          disabled={!s7.connected || tags.length === 0}
          title={s7.connected ? "Write each poll's values to a CSV file" : "Connect to the PLC to log values"}
          onClick={() => void startLogging()}
        >
          Log values to CSV <ProBadge />
        </Button>
      )}
    </div>
  );

  const dataTableEl = (
    <DataTable
      columns={columns}
      data={tableData}
      onRowClick={onRowClick}
      emptyMessage="No tags configured. Add tags in the Tags panel."
      renderCell={(key, row) => {
        if (key === "trend") return renderTrendCell(String(row.name));
        return String(row[key] ?? "");
      }}
    />
  );

  // ── Sidebar: connection + poll rate (tags live in the right sidebar now) ──
  const sidebar = (
    <>
      <div style={{ display: "flex", flexDirection: "column", gap: 10, padding: 14 }}>
        <ConnectionForm
          fields={[
            { name: "host", label: "IP address", type: "text", default: device.host },
            { name: "port", label: "Port", type: "number", default: device.port },
            { name: "rack", label: "Rack", type: "number", default: device.rack },
            { name: "slot", label: "Slot", type: "number", default: device.slot },
          ]}
          onSubmit={handleConnect}
          onDisconnect={handleDisconnect}
          connected={s7.connected}
          loading={s7.loading}
        />
        <ToolsHint app="s7-explorer" show={s7.connected} handoff={toolsHandoff} />
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <label className="vt-label" htmlFor={`poll-${device.id}`} style={{ marginBottom: 0 }}>Poll interval (ms)</label>
          <input
            id={`poll-${device.id}`}
            type="number"
            min={100}
            step={100}
            value={pollMs}
            onChange={(e) => setPollMs(Math.max(100, Number(e.target.value)))}
            className="vt-input"
            style={{ width: 84 }}
          />
        </div>
      </div>
    </>
  );

  // ── Main: tabs (Tags / Diagnostics / Blocks) + bottom (Comm log / Trend) ──
  const main = (
    <>
      <Tabs
        label="Device views"
        value={mainTab}
        onChange={(v) => { if (v === "blocks" && !requirePro("Block manager")) return; setMainTab(v); }}
        items={[
          { value: "tags", label: "Tags" },
          { value: "diagnostics", label: "Diagnostics" },
          { value: "blocks", label: <>Blocks <ProBadge /></> },
        ]}
      />
      <div style={{ flex: 1, minHeight: 0, overflow: "auto", display: "flex", flexDirection: "column" }}>
        {mainTab === "tags" && !pro && allTags.length > 0 && (
          <div style={{ display: "flex", alignItems: "center", gap: 8, padding: "6px 14px", fontSize: "var(--fs-xs)", color: "var(--text-muted)", borderBottom: "1px solid var(--border)" }}>
            <span>{Math.min(allTags.length, FREE_TAG_LIMIT)} of {FREE_TAG_LIMIT} live tags{lockedCount > 0 ? `, ${lockedCount} not polled` : ""}</span>
            <button type="button" style={{ background: "none", border: 0, padding: 0, color: "var(--accent)", cursor: "pointer", font: "inherit" }} onClick={() => requirePro("More than 10 live tags", "tags")}>Pro for more</button>
          </div>
        )}
        {mainTab === "tags" && logBar}
        {mainTab === "tags" && (tags.length === 0
          ? (
            <EmptyState
              compact
              icon={<TagsIcon size={18} strokeWidth={1.75} />}
              title="No tags configured"
              description="Add tags in the Tags panel on the right, or load them from the simulator."
            />
          )
          : dataTableEl)}
        {mainTab === "diagnostics" && <DiagnosticsPanel deviceId={device.id} connected={s7.connected} onLog={onLog} deviceLabel={device.label} />}
        {mainTab === "blocks" && <BlocksPanel deviceId={device.id} connected={s7.connected} />}
      </div>
    </>
  );


  const writeDialog = writing && (() => {
    const doWrite = async (value: string | number | boolean, dataType: string) => {
      const ok = await s7.writeTag(writing.address, dataType, value);
      if (ok) onLog("tx", `[${device.label}] Write ${value} (${dataType}) to ${writing.address}`);
      else onLog("error", `[${device.label}] Write failed to ${writing.address}`);
      if (ok && s7.connected && tags.length > 0) void s7.readTags(toSpecs(tags));
      setWriting(null);
    };
    if (writing.dataType === "Bool") {
      return (
        <Dialog open onClose={() => setWriting(null)} title="Write BOOL" width={280}>
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="mono" style={{ fontSize: "var(--fs-md)", color: "var(--text)" }}>{writing.address}</div>
            <div style={{ display: "flex", gap: 8 }}>
              <Button variant="primary" style={{ flex: 1 }} onClick={() => doWrite(true, "Bool")}>Write TRUE</Button>
              <Button style={{ flex: 1 }} onClick={() => doWrite(false, "Bool")}>Write FALSE</Button>
            </div>
          </div>
        </Dialog>
      );
    }
    return (
      <ValueEditor
        address={writing.address}
        currentValue={writing.value || undefined}
        currentDataType={writing.dataType}
        types={DATA_TYPES.filter((d) => d !== "Bool" && !READ_ONLY_TYPES.includes(d)).map((d) => ({ value: d, label: d }))}
        onSubmit={(value, dataType) => doWrite(value, dataType)}
        onCancel={() => setWriting(null)}
      />
    );
  })();

  const phoneTrend = (
    <div className="vm-body vm-body--fill">
      <PageTitle title="Trend" caption={trendSeries.size > 0 ? `${trendSeries.size} live` : "Add a tag with its chart button on Watch"} />
      <div className="vm-fill">
        <TrendPanel series={Array.from(trendSeries.values())} onRemove={(n) => setTrendSeries((p) => { const m = new Map(p); m.delete(n); return m; })} windowSec={trendWindow} onWindowChange={setTrendWindow} theme={scheme} />
      </div>
    </div>
  );

  if (phone) {
    // Every device keeps its panel mounted (so its connection and polling survive a switch); only the active one shows pages.
    return (
      <div style={{ display: active ? "contents" : "none" }}>
        {phoneTab === "connect" && (
          <PhoneConnect
            device={device}
            connected={s7.connected}
            loading={s7.loading}
            pollMs={pollMs}
            onPollMs={setPollMs}
            chips={phoneChips}
            onConnect={(c) => void handleConnect({ host: c.host, port: c.port, rack: c.rack, slot: c.slot })}
            onDisconnect={handleDisconnect}
            onRename={(label) => renameDevice(device.id, label)}
            onRemove={onRemove}
          />
        )}
        {phoneTab === "watch" && (
          <PhoneWatch
            tags={allTags}
            polledCount={tags.length}
            values={s7.values}
            connected={s7.connected}
            pollCount={s7.pollCount}
            trendNames={trendSeries}
            freeLimit={pro ? null : FREE_TAG_LIMIT}
            onRowClick={(t, formatted) => onRowClick({ name: t.name, address: t.address, type: t.data_type, value: formatted || "—" })}
            onToggleTrend={(name) => { if (trendSeries.has(name) || requirePro("Live trends")) toggleTrend(name); }}
            onEditTags={() => setTagsOpen(true)}
            onConnect={() => setPhoneTab("connect")}
            onPro={() => requirePro("More than 10 live tags", "tags")}
          />
        )}
        {phoneTab === "blocks" && <PhoneBlocks deviceId={device.id} connected={s7.connected} onConnect={() => setPhoneTab("connect")} />}
        {phoneTab === "trend" && phoneTrend}
        {phoneTab === "diagnostics" && (
          <PhoneDiagnostics deviceId={device.id} deviceLabel={device.label} connected={s7.connected} onLog={onLog} onConnect={() => setPhoneTab("connect")} />
        )}
        {tagsOpen && <PhoneTagsSheet device={device} onLoadSim={onLoadSim} onClose={() => setTagsOpen(false)} />}
        {writeDialog}
      </div>
    );
  }

  return (
    <div style={{ display: active ? "flex" : "none", flex: 1, overflow: "hidden", flexDirection: "column", minHeight: 0 }}>
      <div style={{ display: "flex", flex: 1, overflow: "hidden", minHeight: 0 }}>
        <aside className="vt-sidebar" style={{ width: 264, flexShrink: 0, borderRight: "1px solid var(--border)" }}>
          {sidebar}
        </aside>
        <main style={{ display: "flex", flex: 1, flexDirection: "column", overflow: "hidden", minWidth: 0 }}>
          <div style={{ flex: 1, minHeight: 160, overflow: "hidden", display: "flex", flexDirection: "column" }}>
            {main}
          </div>
          <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 140, borderTop: "1px solid var(--border)", overflow: "hidden" }}>
            <Tabs
              label="Bottom views"
              value={bottomTab}
              onChange={(v) => { if (v === "trend" && !requirePro("Live trends")) return; setBottomTab(v); }}
              items={[
                { value: "log", label: "Comm log" },
                { value: "trend", label: <>Trend <ProBadge /></>, count: trendSeries.size > 0 ? trendSeries.size : undefined },
              ]}
            />
            <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column", overflow: "hidden" }}>
              {bottomTab === "log"
                ? <LogPanel entries={log} onExport={(f) => onLog("info", `Log exported to ${f}`)} />
                : <TrendPanel series={Array.from(trendSeries.values())} onRemove={(n) => setTrendSeries((p) => { const m = new Map(p); m.delete(n); return m; })} windowSec={trendWindow} onWindowChange={setTrendWindow} theme="dark" />}
            </div>
          </div>
        </main>
      </div>
      <StatusBar connected={s7.connected} latency={s7.latency} pollCount={s7.pollCount} error={s7.error}>
        <ToolsButton app="s7-explorer" handoff={toolsHandoff} />
      </StatusBar>

      {writeDialog}
    </div>
  );
}
