import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { commands, events, type LiveLine, type LiveStatus } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatClock, useEvent } from "./hooks";

type Row =
  | { kind: "line"; key: string; line: LiveLine }
  | { kind: "paused"; key: string; fromMs: number; toMs: number };

/** Words still being heard, newest per speaker (cloud only; never stored). */
interface Heard {
  startMs: number;
  text: string;
}

function lineKey(l: LiveLine): string {
  return `${l.speaker}-${l.start_ms}`;
}

function toRows(lines: LiveLine[]): Row[] {
  return lines.map((line) => ({ kind: "line", key: lineKey(line), line }));
}

/** Rust keeps `Ja`/`Oni` as the speaker ids; with the language set to English the panel shows Me/Them. */
function speakerLabel(speaker: string, english: boolean): string {
  if (!english) return speaker;
  if (speaker === "Ja") return "Me";
  if (speaker === "Oni") return "Them";
  return speaker;
}

/** How close to the bottom (px) still counts as "following" the transcript. */
const FOLLOW_SLACK = 24;

/**
 * The live draft transcript (spec 2026-11-24): rolling Ja/Oni lines from Rust, RAM only. The
 * note after Stop is made from the full recording, not from these lines.
 */
/** `compact`: the small panel in the Huginn window (no card shadow, shorter footer). */
export function LiveTranscript({ compact = false }: { compact?: boolean } = {}) {
  const [rows, setRows] = useState<Row[]>([]);
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [partials, setPartials] = useState<Record<string, Heard>>({});
  const [status, setStatus] = useState<LiveStatus | null>(null);
  const [english, setEnglish] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const follow = useRef(true);

  const fail = useCallback((e: unknown) => setError(describeError(e)), []);

  const load = useCallback(() => {
    void commands.liveLines().then((lines) => setRows(toRows(lines)), fail);
  }, [fail]);

  // Source and cloud cost, refreshed when something happens (no timer).
  const refreshStatus = useCallback(() => {
    void commands.liveStatus().then(setStatus, () => undefined);
  }, []);

  useEffect(() => {
    void commands.getSettings().then((s) => {
      setOn(s.live_transcript);
      setEnglish(s.language === "En");
    }, fail);
    load();
    refreshStatus();
  }, [fail, load, refreshStatus]);

  useEvent(events.liveLine, (line) => {
    setRows((prev) => {
      const key = lineKey(line);
      return prev.some((r) => r.key === key) ? prev : [...prev, { kind: "line", key, line }];
    });
    // A final from this speaker replaces what was still being heard.
    setPartials((prev) => {
      const next = { ...prev };
      delete next[line.speaker];
      return next;
    });
    refreshStatus();
  });

  useEvent(events.liveLineExtended, (x) => {
    refreshStatus();
    const key = `${x.speaker}-${x.start_ms}`;
    setRows((prev) =>
      prev.map((r) => (r.kind === "line" && r.key === key ? { ...r, line: { ...r.line, text: x.text, end_ms: x.end_ms } } : r)),
    );
    setPartials((prev) => {
      const next = { ...prev };
      delete next[x.speaker];
      return next;
    });
  });

  useEvent(events.livePartial, (p) => {
    setPartials((prev) => {
      const next = { ...prev };
      // An empty partial means nothing is being heard from that speaker any more.
      if (p.text === "") delete next[p.speaker];
      else next[p.speaker] = { startMs: p.start_ms, text: p.text };
      return next;
    });
  });

  // A notice is kept in Rust; re-read the status so the drawer shows it (and drop stale partials:
  // the run that produced them is gone).
  useEvent(events.liveNotice, () => {
    setPartials({});
    refreshStatus();
  });

  useEvent(events.livePaused, (p) => {
    setRows((prev) => [...prev, { kind: "paused", key: `p-${p.from_ms}`, fromMs: p.from_ms, toMs: p.to_ms }]);
  });

  // Follow new lines unless the user scrolled up to read; back at the bottom resumes it.
  useLayoutEffect(() => {
    const el = box.current;
    if (el !== null && follow.current) el.scrollTop = el.scrollHeight;
  }, [rows, partials]);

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
      setPartials({});
      if (next) load();
    }, fail);
  };

  return (
    <section className={compact ? "np-live np-live--compact" : "np-live"} aria-label="Live transcript">
      <div className="np-live__lines" ref={box} onScroll={onScroll} lang="sr">
        {on === false && <p className="np-live__empty">Live transcript is off.</p>}
        {on !== false && rows.length === 0 && (
          <p className="np-live__empty">Listening. Lines appear here a few seconds after they are said.</p>
        )}
        {(status?.notices ?? []).map((text, i) => (
          <p key={`notice-${i}`} className="np-live__paused">
            {text}
          </p>
        ))}
        {rows.map((r) =>
          r.kind === "paused" ? (
            <p key={r.key} className="np-live__paused">
              Live paused {formatClock(r.fromMs / 1000)} to {formatClock(r.toMs / 1000)} (making the previous note)
            </p>
          ) : (
            <p key={r.key} className="np-live__line">
              <span className="np-live__time">{formatClock(r.line.start_ms / 1000)}</span>
              <span className="np-live__who">{speakerLabel(r.line.speaker, english)}</span>
              <span>{r.line.text}</span>
            </p>
          ),
        )}
        {Object.entries(partials).map(([speaker, p]) => (
          <p key={`partial-${speaker}`} className="np-live__line np-live__line--partial">
            <span className="np-live__time">{formatClock(p.startMs / 1000)}</span>
            <span className="np-live__who">{speakerLabel(speaker, english)}</span>
            <span>{p.text}</span>
          </p>
        ))}
      </div>
      <div className="np-live__foot">
        <span className="np-live__note">
          {status?.source === "cloud"
            ? `Cloud (Speechmatics) · ~${"$"}${(status.cost_usd ?? 0).toFixed(2)} so far.${compact ? "" : " The note is made from the full recording after Stop."}`
            : compact
              ? "Draft"
              : "Draft. The note is made from the full recording after Stop."}
        </span>
        <label className="np-live__toggle">
          <input type="checkbox" checked={on === true} disabled={on === null} onChange={toggle} />
          Live transcript
        </label>
      </div>
      {error !== null && <p className="np-error">{error}</p>}
    </section>
  );
}
