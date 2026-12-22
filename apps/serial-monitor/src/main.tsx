import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ProProvider, UpdateProvider } from "@mactools/ui";
import App from "./App";
import "./styles.css";

const PRO_FEATURES = [
  "Copy and export the full communication log (CSV)",
  "Unlimited log scrollback",
  "Send macros and repeat-send at a fixed interval",
  "Unlimited saved port profiles",
  "Several ports open side by side",
  "Capture all traffic to a CSV file",
];

// Center and size the window on launch
async function initWindow() {
  const win = getCurrentWindow();
  await win.setSize(new (await import("@tauri-apps/api/dpi")).LogicalSize(1100, 720));
  await win.center();
}

initWindow().catch(() => {});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ProProvider appName="Serial Monitor" features={PRO_FEATURES}>
      <UpdateProvider appName="Serial Monitor">
        <App />
      </UpdateProvider>
    </ProProvider>
  </React.StrictMode>,
);
