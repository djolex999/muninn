import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { commands, events, type LiveLine } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatClock, useEvent } from "./hooks";

type Row =
  | { kind: "line"; key: string; line: LiveLine }
  | { kind: "paused"; key: string; fromMs: number; toMs: number };

function lineKey(l: LiveLine): string {
  return `${l.speaker}-${l.start_ms}`;
}

function toRows(lines: LiveLine[]): Row[] {
  return lines.map((line) => ({ kind: "line", key: lineKey(line), line }));
}

/** How close to the bottom (px) still counts as "following" the transcript. */
const FOLLOW_SLACK = 24;

/**
 * The live draft transcript (spec 2026-11-24): rolling Ja/Oni lines from Rust, RAM only. The
 * note after Stop is made from the full recording, not from these lines.
 */
export function LiveTranscript() {
  const [rows, setRows] = useState<Row[]>([]);
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const follow = useRef(true);

  const fail = useCallback((e: unknown) => setError(describeError(e)), []);

  const load = useCallback(() => {
    void commands.liveLines().then((lines) => setRows(toRows(lines)), fail);
  }, [fail]);

  useEffect(() => {
    void commands.getSettings().then((s) => setOn(s.live_transcript), fail);
    load();
  }, [fail, load]);

  useEvent(events.liveLine, (line) => {
    setRows((prev) => {
      const key = lineKey(line);
      return prev.some((r) => r.key === key) ? prev : [...prev, { kind: "line", key, line }];
    });
  });

  useEvent(events.livePaused, (p) => {
    setRows((prev) => [...prev, { kind: "paused", key: `p-${p.from_ms}`, fromMs: p.from_ms, toMs: p.to_ms }]);
  });

  // Follow new lines unless the user scrolled up to read; back at the bottom resumes it.
  useLayoutEffect(() => {
    const el = box.current;
    if (el !== null && follow.current) el.scrollTop = el.scrollHeight;
  }, [rows]);

  const onScroll = () => {
    const el = box.current;
    if (el === null) return;
    follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < FOLLOW_SLACK;
  };

  const toggle = () => {
    if (on === null) return;
    const next = !on;
    commands.setLiveTranscript(next).then(() => {
      setOn(next);
      setError(null);
      if (next) load();
    }, fail);
  };

  return (
    <section className="np-live" aria-label="Live transcript">
      <div className="np-live__lines" ref={box} onScroll={onScroll} lang="sr">
        {on === false && <p className="np-live__empty">Live transcript is off.</p>}
        {on !== false && rows.length === 0 && (
          <p className="np-live__empty">Listening. Lines appear here a few seconds after they are said.</p>
        )}
        {rows.map((r) =>
          r.kind === "paused" ? (
            <p key={r.key} className="np-live__paused">
              Live paused {formatClock(r.fromMs / 1000)} to {formatClock(r.toMs / 1000)} (making the previous note)
            </p>
          ) : (
            <p key={r.key} className="np-live__line">
              <span className="np-live__time">{formatClock(r.line.start_ms / 1000)}</span>
              <span className="np-live__who">{r.line.speaker}</span>
              <span>{r.line.text}</span>
            </p>
          ),
        )}
      </div>
      <div className="np-live__foot">
        <span className="np-live__note">Draft. The note is made from the full recording after Stop.</span>
        <label className="np-live__toggle">
          <input type="checkbox" checked={on === true} disabled={on === null} onChange={toggle} />
          Live transcript
        </label>
      </div>
      {error !== null && <p className="np-error">{error}</p>}
    </section>
  );
}
