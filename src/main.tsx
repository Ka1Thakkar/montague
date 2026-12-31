import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { AgentWindow } from "./AgentWindow";
import { PreviewWindow } from "./PreviewWindow";
import { isPanel } from "./panels";
import { followFonts } from "./fonts";
import { followTheme } from "./theme";

followTheme();
followFonts();
if (navigator.userAgent.includes("Mac")) document.documentElement.classList.add("mac");

// Every window loads this page; its label says which view it is.
const label = getCurrentWindow().label;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {label === "preview" ? <PreviewWindow /> : label === "agent" ? <AgentWindow /> : <App panel={isPanel(label) ? label : undefined} />}
  </React.StrictMode>,
);
