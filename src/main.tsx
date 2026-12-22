import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { AgentWindow } from "./AgentWindow";
import { PreviewWindow } from "./PreviewWindow";
import { followTheme } from "./theme";

followTheme();
if (navigator.userAgent.includes("Mac")) document.documentElement.classList.add("mac");

// Every window loads this page; its label says which view it is.
const label = getCurrentWindow().label;
const Root = label === "preview" ? PreviewWindow : label === "agent" ? AgentWindow : App;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
