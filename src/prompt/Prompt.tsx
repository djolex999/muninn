import { useCallback, useEffect, useState } from "react";
import { commands, events, type PromptInfo } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { useEvent } from "../notepad/hooks";
import "./prompt.css";

/** The "Snimam?" window. Rust owns the prompt; this only shows it and sends the answer. */
export function Prompt() {
  const [prompt, setPrompt] = useState<PromptInfo | null>(null);
  const [error, setError] = useState<string | undefined>(undefined);

  const refresh = useCallback(() => {
    commands
      .currentPrompt()
      .then(setPrompt)
      .catch((e: unknown) => setError(describeError(e)));
  }, []);

  // The window is created before this page has loaded, so ask once on mount.
  useEffect(refresh, [refresh]);
  useEvent(events.promptChanged, refresh);

  if (prompt === null) return <div className="prompt" />;

  const inPerson = prompt.kind === "InPerson";
  const vir = prompt.kind === "VirAsk";
  const answer = (choice: "Record" | "NotNow") => {
    commands.answerPrompt(prompt.id, choice).catch((e: unknown) => setError(describeError(e)));
  };

  return (
    <div className="prompt" role="alertdialog" aria-label={vir ? "Send to Vir" : inPerson ? "In-person meeting" : "Meeting detected"}>
      <div className="prompt__head">
        <div className="prompt__tile" aria-hidden="true">
          <div className="prompt__dot" />
        </div>
        <div className="prompt__text">
          <div className="prompt__top">
            <span className="prompt__app">Muninn</span>
            <span className="prompt__when">now</span>
          </div>
          <span className="prompt__title">{prompt.title}</span>
          <span className="prompt__body">{prompt.body}</span>
          {error !== undefined && <span className="prompt__error">{error}</span>}
        </div>
      </div>
      <div className="prompt__buttons">
        <button
          className={inPerson || vir ? "prompt__btn prompt__btn--dark" : "prompt__btn prompt__btn--record"}
          onClick={() => answer("Record")}
        >
          {vir ? "Send" : inPerson ? "Ask and record" : "Record"}
        </button>
        <button className="prompt__btn" onClick={() => answer("NotNow")}>
          {vir || inPerson ? "Skip" : "Not now"}
        </button>
      </div>
    </div>
  );
}
