import { getCurrentWindow } from "@tauri-apps/api/window";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Popover } from "./popover/Popover";
import "./shared/tokens.css";

const root = document.getElementById("root");
if (!root) throw new Error("#root missing from index.html");

// One index.html for every window; the window label picks the root component.
// M0 has only the popover; the meetings window arrives at M4.
const label = getCurrentWindow().label;

createRoot(root).render(
  <StrictMode>{label === "popover" ? <Popover /> : null}</StrictMode>,
);
