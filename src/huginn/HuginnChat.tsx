import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { commands, events, type ChatTurn, type LiveChat, type LiveToggles } from "../bindings";
import { formatClock, useEvent, useRecordingNow } from "../notepad/hooks";
import { LiveTranscript } from "../notepad/LiveTranscript";
import { ReferencePanel } from "./ReferencePanel";
import "../notepad/notepad.css";
import { describeError } from "../popover/useRecorder";
import "./huginn.css";

const SHOW_KEY = "huginn.showTranscript";
const AUTO_KEY = "huginn.auto";
/** How often Huginn looks on his own; Rust skips the call when too little new was said. */
/** Rust decides what runs per tick: a general look at most every 90 s, an interview as soon as they ask. */
const NUDGE_EVERY_MS = 15_000;

/** A remembered on/off (default on); storage may be unavailable, then it just starts on. */
function readFlag(key: string): boolean {
  try {
    return window.localStorage.getItem(key) !== "0";
  } catch {
    return true;
  }
}

/** A remembered switch that starts off (Answers, Asks): only an explicit "1" counts as on. */
function readOff(key: string): boolean {
  try {
    return window.localStorage.getItem(key) === "1";
  } catch {
    return false;
  }
}

const LANE_KEYS: Record<keyof LiveToggles, string> = {
  answer_questions: "huginn.answers",
  catch_asks: "huginn.asks",
};

function writeFlag(key: string, on: boolean) {
  try {
    window.localStorage.setItem(key, on ? "1" : "0");
  } catch {
    // Only a convenience: it starts on again next time.
  }
}

/**
 * The Huginn chat (2026-11-26): its own window next to the call. Every message goes to Claude
 * with fresh context (the last minutes of the live transcript, your notes, the brief) plus the
 * conversation so far. With Auto on he also speaks up on his own. RAM only, per recording.
 */
export function HuginnChat() {
  const [showTranscript, setShowTranscript] = useState(() => readFlag(SHOW_KEY));
  const [showReference, setShowReference] = useState(false);
  const [auto, setAuto] = useState(() => readFlag(AUTO_KEY));
  const [toggles, setToggles] = useState<LiveToggles>({ answer_questions: false, catch_asks: false });
  const rec = useRecordingNow();
  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [pending, setPending] = useState<string | null>(null);
  const [streaming, setStreaming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cost, setCost] = useState(0);
  const [draft, setDraft] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);

  const apply = (st: LiveChat) => {
    setTurns(st.turns);
    setPending(st.pending ?? null);
    setStreaming(st.streaming ?? null);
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
    void commands.huginnToggles().then(
      (t) => {
        if (!cancelled) setToggles(t);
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
  }, [turns, pending, streaming, error]);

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

  // Huginn listens to meetings only (an in-person recording has no live transcript for him).
  const recording = rec?.active === true && rec.kind === "Meeting";

  const toggleTranscript = () => {
    const next = !showTranscript;
    setShowTranscript(next);
    writeFlag(SHOW_KEY, next);
  };

  const toggleAuto = () => {
    const next = !auto;
    setAuto(next);
    writeFlag(AUTO_KEY, next);
  };

  // Rust starts a look on each new line from them, so it must know whether Auto is on. A new
  // recording starts with Auto unknown there (quiet), so tell it again; Auto off also switches
  // both lanes off.
  useEffect(() => {
    if (!recording) return;
    let cancelled = false;
    void commands
      .setHuginnAuto(auto)
      .then(() =>
        commands.setHuginnToggles(
          // Auto on: the lanes come back as you left them; Auto off: both off (what you chose stays remembered).
          auto
            ? { answer_questions: readOff(LANE_KEYS.answer_questions), catch_asks: readOff(LANE_KEYS.catch_asks) }
            : { answer_questions: false, catch_asks: false },
        ),
      )
      .then(
        (t) => {
          if (!cancelled) setToggles(t);
        },
        (e: unknown) => setError(describeError(e)),
      );
    return () => {
      cancelled = true;
    };
  }, [recording, auto]);

  const flip = (key: keyof LiveToggles) => {
    const next = !toggles[key];
    commands.setHuginnToggles({ ...toggles, [key]: next }).then(
      (t) => {
        setToggles(t);
        writeFlag(LANE_KEYS[key], next);
      },
      (e: unknown) => setError(describeError(e)),
    );
  };

  // Huginn looks on his own while this window is open during a meeting. What he says arrives
  // as the `liveChat` event; a failed look shows its error once and the next tick tries again.
  useEffect(() => {
    if (!recording || !auto) return;
    const id = window.setInterval(() => {
      commands.huginnNudge().catch((e: unknown) => setError(describeError(e)));
    }, NUDGE_EVERY_MS);
    return () => window.clearInterval(id);
  }, [recording, auto]);

  return (
    <div className="hg">
      <header className="hg-head">
        <span className="hg-title">Huginn</span>
        <span className="hg-cost">{cost > 0 ? `~$${cost.toFixed(2)} this call` : recording ? "Listening" : ""}</span>
        {recording && (
          <button
            className="hg-toggle"
            aria-pressed={auto}
            title="Huginn speaks up on his own when something is worth saying; in an interview, he suggests an answer when they ask you something"
            onClick={toggleAuto}
          >
            {auto ? "Auto on" : "Auto off"}
          </button>
        )}
        {recording && auto && (
          <button
            className="hg-toggle"
            aria-pressed={toggles.answer_questions}
            title="Huginn answers when they ask you something, from your brief, notes and reference"
            onClick={() => flip("answer_questions")}
          >
            {toggles.answer_questions ? "Answers on" : "Answers off"}
          </button>
        )}
        {recording && auto && (
          <button
            className="hg-toggle"
            aria-pressed={toggles.catch_asks}
            title="Huginn notes requests and promises aimed at you, and offers them as commitments after the call"
            onClick={() => flip("catch_asks")}
          >
            {toggles.catch_asks ? "Asks on" : "Asks off"}
          </button>
        )}
        {recording && (
          <button className="hg-toggle" aria-pressed={showTranscript} onClick={toggleTranscript}>
            {showTranscript ? "Hide transcript" : "Transcript"}
          </button>
        )}
        <button className="hg-toggle" aria-pressed={showReference} onClick={() => setShowReference((v) => !v)}>
          Reference
        </button>
      </header>

      {showReference && <ReferencePanel />}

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
                ? "Ask me anything about the call: what I think of an offer, what they meant, what to ask next. I read the last 10 minutes of the live transcript and your notes. With Auto on I speak up myself when something is worth saying."
                : "I'm here while a meeting records. Start a recording and ask me anything during the call."}
          </p>
        )}
        {turns.map((t, i) => (
          <div key={i} className={`hg-turn hg-turn--${t.role === "User" ? "me" : "huginn"}${t.proactive ? " hg-turn--own" : ""}`}>
            <p className="hg-bubble">{t.text}</p>
            <span className="hg-time">
              {t.proactive ? "On his own · " : ""}
              {formatClock(t.at_ms / 1000)}
            </span>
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
        {streaming !== null && (
          <div className="hg-turn hg-turn--huginn hg-turn--own">
            <p className="hg-bubble" aria-live="polite">
              {streaming}
            </p>
            <span className="hg-time">On his own · writing…</span>
          </div>
        )}
        {error !== null && <p className="hg-error">{error}</p>}
      </div>

      <div className="hg-compose">
        <textarea
          ref={input}
          className="hg-input"
          rows={2}
          placeholder={recording ? "What do you think about this?" : "No meeting is recording"}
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
