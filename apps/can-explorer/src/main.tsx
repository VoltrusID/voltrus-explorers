import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ProProvider, UpdateProvider } from "@mactools/ui";
import "./styles.css";

const PRO_FEATURES = [
  "Cyclic transmit of any number of frames",
  "Sending a DBC message by its signal values",
  "Rules that answer frames, scripts and fuzzing",
  "Bridging two CAN buses",
  "Live trends of decoded signals",
  "Recording every frame to a candump file",
  "Compare two recordings, and finders for on/off and smoothly changing signals",
  "Live OBD-II values and your own UDS values, with charts",
  "Trace export as candump, CSV, GVRET, Vector ASC or PCAN TRC",
  "Replay of candump logs onto the bus, with speed and ID filter",
  "Bus simulator: a genset speaking J1939, CANopen and OBD-II",
  "Unlimited saved interface profiles",
];

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ProProvider appName="CAN Explorer" features={PRO_FEATURES}>
      <UpdateProvider appName="CAN Explorer">
        <App />
      </UpdateProvider>
    </ProProvider>
  </React.StrictMode>,
);
