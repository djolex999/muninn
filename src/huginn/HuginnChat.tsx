import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { commands, events, type ChatTurn, type LiveChat } from "../bindings";
import { formatClock, useEvent, useRecordingNow } from "../notepad/hooks";
import { LiveTranscript } from "../notepad/LiveTranscript";
import "../notepad/notepad.css";
import { describeError } from "../popover/useRecorder";
import "./huginn.css";

/**
 * The Huginn chat (2026-11-26): its own window next to the call. Every message goes to Claude
 * with fresh context (the last minutes of the live transcript, your notes, the brief) plus the
 * conversation so far. RAM only, for the recording that runs now.
 */
const SHOW_KEY = "huginn.showTranscript";

function readShow(): boolean {
  try {
    return window.localStorage.getItem(SHOW_KEY) !== "0";
  } catch {
    return true;
  }
}

export function HuginnChat() {
  const [showTranscript, setShowTranscript] = useState(readShow);
  const rec = useRecordingNow();
  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cost, setCost] = useState(0);
  const [draft, setDraft] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);

  const apply = (st: LiveChat) => {
    setTurns(st.turns);
    setPending(st.pending ?? null);
    setError(st.error ?? null);
    setCost(st.cost_usd ?? 0);
  };

  // A window opened mid-call gets the conversation so far; a new recording starts empty.
  useEffect(() => {
    let cancelled = false;
    void commands.huginnChatState().then(
      (st) => {
        if (!cancelled) apply(st);
      },
      (e: unknown) => setError(describeError(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [rec?.active]);

  useEvent(events.liveChat, apply);

  useEffect(() => {
    box.current?.scrollTo({ top: box.current.scrollHeight });
  }, [turns, pending, error]);

  useEffect(() => {
    input.current?.focus();
  }, []);

  const send = () => {
    const text = draft.trim();
    if (text === "" || pending !== null) return;
    setDraft("");
    setError(null);
    setPending(text);
    // The answer and the new state arrive as the `liveChat` event; only a refusal before it
    // (a second message while one runs) needs handling here.
    commands.huginnChat(text).catch((e: unknown) => {
      setPending(null);
      setError(describeError(e));
      setDraft(text);
    });
  };

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      send();
    }
  };

  const recording = rec?.active === true;

  const toggleTranscript = () => {
    const next = !showTranscript;
    setShowTranscript(next);
    try {
      window.localStorage.setItem(SHOW_KEY, next ? "1" : "0");
    } catch {
      // Only a convenience: the panel just opens again next time.
    }
  };

  return (
    <div className="hg">
      <header className="hg-head">
        <span className="hg-title">Huginn</span>
        <span className="hg-cost">{cost > 0 ? `~$${cost.toFixed(2)} this call` : recording ? "Listening" : ""}</span>
        {recording && (
          <button className="hg-toggle" aria-pressed={showTranscript} onClick={toggleTranscript}>
            {showTranscript ? "Hide transcript" : "Transcript"}
          </button>
        )}
      </header>

      {recording && showTranscript && (
        <div className="hg-transcript">
          <LiveTranscript compact />
        </div>
      )}

      <div className="hg-turns" ref={box} lang="sr">
        {turns.length === 0 && pending === null && (
          <p className="hg-empty">
            {rec === null
              ? "Loading…"
              : recording
                ? "Ask me anything about the call: what I think of an offer, what they meant, what to ask next. I read the last 10 minutes of the live transcript and your notes."
                : "I'm here while a meeting records. Start a recording and ask me anything during the call."}
          </p>
        )}
        {turns.map((t, i) => (
          <div key={i} className={`hg-turn hg-turn--${t.role === "User" ? "me" : "huginn"}`}>
            <p className="hg-bubble">{t.text}</p>
            <span className="hg-time">{formatClock(t.at_ms / 1000)}</span>
          </div>
        ))}
        {pending !== null && (
          <>
            <div className="hg-turn hg-turn--me">
              <p className="hg-bubble">{pending}</p>
            </div>
            <div className="hg-turn hg-turn--huginn">
              <p className="hg-bubble hg-bubble--thinking" role="status">
                Thinking…
              </p>
            </div>
          </>
        )}
        {error !== null && <p className="hg-error">{error}</p>}
      </div>

      <div className="hg-compose">
        <textarea
          ref={input}
          className="hg-input"
          rows={2}
          placeholder={recording ? "Šta misliš o ovome?" : "No meeting is recording"}
          aria-label="Message to Huginn"
          value={draft}
          disabled={!recording}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKey}
        />
        <button className="hg-send" onClick={send} disabled={!recording || pending !== null || draft.trim() === ""}>
          Send
        </button>
      </div>
    </div>
  );
}
