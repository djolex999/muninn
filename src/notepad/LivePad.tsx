import { memo, useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { commands, events, type LineKind, type NoteLine_Serialize, type Tag } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatLongDate } from "../shared/dates";
import { hasModKey, MOD_LABEL } from "../shared/platform";
import { formatClock, useEvent } from "./hooks";
import { BriefRow, HuginnStrip } from "./HuginnStrip";
import { LiveTranscript } from "./LiveTranscript";

const DEBOUNCE_MS = 300;
const MAX_CHARS = 2000;

interface Row {
  id: string;
  text: string;
  tag: Tag | null;
  kind: LineKind;
  /** Session milliseconds from Rust; null for a row Rust has not seen yet. */
  tMs: number | null;
}

const TAG_LABEL: Record<Tag, string> = { Action: "Action", Decision: "Decision", Question: "Question" };
const TAG_KEYS: Record<string, Tag> = { "1": "Action", "2": "Decision", "3": "Question" };

function emptyRow(): Row {
  return { id: crypto.randomUUID(), text: "", tag: null, kind: "Text", tMs: null };
}

function fromLine(l: NoteLine_Serialize): Row {
  return { id: l.id, text: l.text, tag: l.tag, kind: l.kind, tMs: l.t_ms };
}

/** An empty typing row always waits at the end. */
function withDraft(rows: Row[]): Row[] {
  const last = rows[rows.length - 1];
  return last !== undefined && last.kind === "Text" && last.text === "" ? rows : [...rows, emptyRow()];
}

function FlagIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M4 22V4a1 1 0 0 1 1-1h13l-3 5 3 5H5" />
    </svg>
  );
}

/** `Listening · mm:ss`, from the recorder's own clock. Its own component so the 15 Hz level
 *  events do not re-render the rows. */
const Pill = memo(function Pill({
  startMs,
  liveOpen,
  onLive,
  onHuginn,
}: {
  startMs: number;
  liveOpen: boolean;
  onLive: () => void;
  onHuginn: (catchUp: boolean) => void;
}) {
  const [elapsed, setElapsed] = useState(startMs);
  useEvent(events.levels, (l) => setElapsed(l.elapsed_ms));
  return (
    <div className="np-pill">
      <span className="np-pill__dot" aria-hidden="true" />
      <span className="np-pill__time">Listening · {formatClock(elapsed / 1000)}</span>
      <button className="np-pill__btn" title="Ask Huginn (⌘⇧J from any app)" onClick={() => onHuginn(false)}>
        Huginn
      </button>
      <button className="np-pill__btn" onClick={() => onHuginn(true)}>
        What did I miss?
      </button>
      <button className="np-pill__btn" title="Talk to Huginn in his own window" onClick={() => void commands.openWindow("huginn")}>
        Chat
      </button>
      <button className="np-pill__btn" aria-pressed={liveOpen} onClick={onLive}>
        {liveOpen ? "Hide transcript" : "Transcript"}
      </button>
    </div>
  );
});

export function LivePad({ title }: { title: string }) {
  const [rows, setRows] = useState<Row[]>(() => [emptyRow()]);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [startedAt, setStartedAt] = useState<Date | null>(null);
  const [elapsedAtOpen, setElapsedAtOpen] = useState(0);
  const [liveOpen, setLiveOpen] = useState(false);
  const toggleLive = useCallback(() => setLiveOpen((o) => !o), []);
  // The answer arrives as the `liveHuginn` event (HuginnStrip); a press while one runs is refused
  // by Rust and needs no message here.
  const askHuginn = useCallback((catchUp: boolean) => {
    void commands.huginnLive(catchUp).catch(() => undefined);
  }, []);

  // Mirrors of state for timers and handlers that must see the latest rows.
  const latest = useRef(rows);
  latest.current = rows;
  const timers = useRef(new Map<string, number>());
  const sent = useRef(new Set<string>());
  const inputs = useRef(new Map<string, HTMLInputElement>());

  const fail = useCallback((e: unknown) => setError(describeError(e)), []);

  const send = useCallback(
    (id: string) => {
      const row = latest.current.find((r) => r.id === id);
      if (row === undefined || row.kind !== "Text") return;
      const empty = row.text.trim() === "";
      // Rust ignores empty text on an unseen id, so there is nothing to send for a blank row.
      if (empty && !sent.current.has(id)) return;
      // Empty text on a known id removes the line in Rust: a later keystroke is a new line.
      if (empty) sent.current.delete(id);
      else sent.current.add(id);
      commands.notepadUpsertLine(row.id, row.text, row.tag).then(() => setError(null), fail);
    },
    [fail],
  );

  const flush = useCallback(
    (id: string) => {
      const t = timers.current.get(id);
      if (t !== undefined) {
        window.clearTimeout(t);
        timers.current.delete(id);
      }
      send(id);
    },
    [send],
  );

  // Load what Rust has (a re-opened window restores its state) and when the recording began.
  useEffect(() => {
    let cancelled = false;
    void commands.notepadLines().then((lines) => {
      if (cancelled) return;
      for (const l of lines) sent.current.add(l.id);
      setRows(withDraft(lines.map(fromLine)));
    }, fail);
    void commands.recordingStatus().then((s) => {
      if (cancelled) return;
      setElapsedAtOpen(s.elapsed_ms);
      setStartedAt(new Date(Date.now() - s.elapsed_ms));
    }, fail);
    return () => {
      cancelled = true;
    };
  }, [fail]);

  // A marked moment from the global shortcut: add the rows Rust has and this window lacks.
  useEvent(events.notepadChanged, () => {
    void commands.notepadLines().then((lines) => {
      setRows((prev) => {
        const known = new Set(prev.map((r) => r.id));
        const fresh = lines.filter((l) => l.kind === "Moment" && !known.has(l.id)).map(fromLine);
        if (fresh.length === 0) return prev;
        const last = prev[prev.length - 1];
        const draft = last !== undefined && last.kind === "Text" && last.text === "";
        return draft ? [...prev.slice(0, -1), ...fresh, last] : withDraft([...prev, ...fresh]);
      });
    }, fail);
  });

  // "Add to notes" from Huginn wrote a line in Rust: show the lines this window does not have yet.
  const reloadFromRust = useCallback(() => {
    void commands.notepadLines().then((lines) => {
      setRows((prev) => {
        const known = new Set(prev.map((r) => r.id));
        const fresh = lines.filter((l) => !known.has(l.id)).map(fromLine);
        if (fresh.length === 0) return prev;
        for (const r of fresh) sent.current.add(r.id);
        const last = prev[prev.length - 1];
        const draft = last !== undefined && last.kind === "Text" && last.text === "";
        return draft ? [...prev.slice(0, -1), ...fresh, last] : withDraft([...prev, ...fresh]);
      });
    }, fail);
  }, [fail]);

  // Focus a row that was just created or revealed by Backspace.
  useEffect(() => {
    if (focusId === null) return;
    inputs.current.get(focusId)?.focus();
    setFocusId(null);
  }, [focusId, rows]);

  // Timers die with the window; blur and Enter have already sent everything that matters.
  useEffect(() => {
    const pending = timers.current;
    return () => {
      for (const t of pending.values()) window.clearTimeout(t);
    };
  }, []);

  const onChange = (id: string, text: string) => {
    setRows((prev) => prev.map((r) => (r.id === id ? { ...r, text } : r)));
    // `latest` is only updated on render; edit it now so send() sees this keystroke.
    latest.current = latest.current.map((r) => (r.id === id ? { ...r, text } : r));
    if (!sent.current.has(id)) {
      // The first keystroke of a row stamps it: do not wait for the debounce.
      send(id);
      return;
    }
    const old = timers.current.get(id);
    if (old !== undefined) window.clearTimeout(old);
    timers.current.set(id, window.setTimeout(() => flush(id), DEBOUNCE_MS));
  };

  const setTag = (id: string, tag: Tag) => {
    const next = latest.current.map((r) => (r.id === id ? { ...r, tag: r.tag === tag ? null : tag } : r));
    latest.current = next;
    setRows(next);
    flush(id);
  };

  const removeRow = (id: string) => {
    const t = timers.current.get(id);
    if (t !== undefined) window.clearTimeout(t);
    timers.current.delete(id);
    if (sent.current.delete(id)) {
      commands.notepadRemoveLine(id).then(() => setError(null), fail);
    }
    setRows((prev) => withDraft(prev.filter((r) => r.id !== id)));
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>, row: Row, index: number) => {
    if (hasModKey(e) && !e.shiftKey && !e.altKey) {
      const tag = TAG_KEYS[e.key];
      if (tag !== undefined) {
        e.preventDefault();
        setTag(row.id, tag);
      }
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (row.text.trim() === "") return;
      flush(row.id);
      const next = emptyRow();
      setRows((prev) => [...prev.slice(0, index + 1), next, ...prev.slice(index + 1)]);
      setFocusId(next.id);
    } else if (e.key === "Backspace" && row.text === "" && rows.length > 1) {
      e.preventDefault();
      const before = rows[index - 1] ?? rows[index + 1];
      removeRow(row.id);
      if (before !== undefined) setFocusId(before.id);
    }
  };

  return (
    <div className="np">
      <header className="np-head">
        <h1 className="np-title">{title === "" ? "Meeting" : title}</h1>
        <div className="np-chips">
          {startedAt !== null && <span className="np-chip-meta">{formatLongDate(startedAt)}</span>}
          <span className="np-chip-meta">Me + Others</span>
        </div>
      </header>

      <main className="np-lines" lang="sr">
        <BriefRow />
        <HuginnStrip onAdded={reloadFromRust} />
        {rows.map((row, index) =>
          row.kind === "Moment" ? (
            <div key={row.id} className="np-row np-row--moment">
              <FlagIcon />
              <span>Moment {formatClock((row.tMs ?? 0) / 1000)}</span>
              <button className="np-x" aria-label="Remove this moment" onClick={() => removeRow(row.id)}>
                ×
              </button>
            </div>
          ) : (
            <div key={row.id} className="np-row">
              <input
                ref={(el) => {
                  if (el) inputs.current.set(row.id, el);
                  else inputs.current.delete(row.id);
                }}
                className="np-input"
                type="text"
                value={row.text}
                maxLength={MAX_CHARS}
                placeholder={index === 0 && rows.length === 1 ? "Type a rough note, Enter for a new line" : ""}
                aria-label="Note line"
                onChange={(e) => onChange(row.id, e.target.value)}
                onBlur={() => flush(row.id)}
                onKeyDown={(e) => onKeyDown(e, row, index)}
              />
              {row.tag !== null && <span className="np-tag">{TAG_LABEL[row.tag]}</span>}
            </div>
          ),
        )}
        {error !== null && <p className="np-error">{error}</p>}
        <p className="np-hint">
          {MOD_LABEL}1 Action · {MOD_LABEL}2 Decision · {MOD_LABEL}3 Question here, {MOD_LABEL}M marks a moment and {MOD_LABEL}⇧J asks Huginn from any app. Every line is
          stamped to the recording; the summary is built around what you write.
        </p>
      </main>

      <footer className="np-foot">
        {liveOpen && <LiveTranscript />}
        <Pill startMs={elapsedAtOpen} liveOpen={liveOpen} onLive={toggleLive} onHuginn={askHuginn} />
      </footer>
    </div>
  );
}
