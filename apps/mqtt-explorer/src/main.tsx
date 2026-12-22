import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ProProvider, UpdateProvider } from "@mactools/ui";
import "./styles.css";

const PRO_FEATURES = [
  "Embedded local broker with auth, TLS and WebSocket",
  "More than one saved connection profile",
  "Custom CA, client certificates and Last Will",
  "Message history export to CSV",
  "Sparkplug B and protobuf payload decoding",
  "Charts of numeric topic values",
  "Several simultaneous connections",
  "Bulk-clear retained messages",
];

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ProProvider appName="MQTT Explorer" features={PRO_FEATURES}>
      <UpdateProvider appName="MQTT Explorer">
        <App />
      </UpdateProvider>
    </ProProvider>
  </React.StrictMode>,
);
