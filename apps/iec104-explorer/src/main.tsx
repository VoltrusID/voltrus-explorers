import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ProProvider, UpdateProvider } from "@mactools/ui";
import "./styles.css";

const PRO_FEATURES = [
  "All points live (Community shows 10)",
  "Commands: single, double, step and set points, with select and execute",
  "Counter interrogation, freeze and reset",
  "Clock synchronisation and test command",
  "Controlled station simulator with templates",
  "Fault injection: withheld acknowledgements, silent TESTFR, event bursts, interlocks",
  "Tag list CSV import and export",
  "Full sequence-of-events history",
];

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ProProvider appName="IEC 104 Explorer" features={PRO_FEATURES}>
      <UpdateProvider appName="IEC 104 Explorer">
        <App />
      </UpdateProvider>
    </ProProvider>
  </React.StrictMode>,
);
