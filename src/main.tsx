import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { StrictMode, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { HuginnChat } from "./huginn/HuginnChat";
import { Meetings } from "./meetings/Meetings";
import { Notepad } from "./notepad/Notepad";
import { Onboarding } from "./onboarding/Onboarding";
import { Popover } from "./popover/Popover";
import { Prompt } from "./prompt/Prompt";
import { Settings } from "./settings/Settings";
import { initTheme } from "./shared/theme";
import "./shared/tokens.css";

initTheme();

const root = document.getElementById("root");
if (!root) throw new Error("#root missing from index.html");

// One index.html for every window; the window label picks the root component.
const label = getCurrentWindow().label;

function screenFor(windowLabel: string): ReactElement | null {
  switch (windowLabel) {
    case "popover":
      return <Popover />;
    case "meetings":
      return <Meetings />;
    case "settings":
      return <Settings />;
    case "onboarding":
      return <Onboarding />;
    case "notepad":
      return <Notepad />;
    case "prompt":
      return <Prompt />;
    case "huginn":
      return <HuginnChat />;
    default:
      return null;
  }
}

const queryClient = new QueryClient({
  // The notes folder and settings live on disk and in Rust: a short stale time is enough, and
  // a failed read should not retry in a loop.
  defaultOptions: { queries: { staleTime: 5_000, retry: false } },
});

createRoot(root).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>{screenFor(label)}</QueryClientProvider>
  </StrictMode>,
);
