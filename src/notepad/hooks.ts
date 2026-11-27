import { useEffect, useRef, useState } from "react";
import { commands, events, type SessionKind } from "../bindings";

/** `mm:ss`, or `h:mm:ss` from one hour. */
export function formatClock(totalSeconds: number): string {
  const total = Math.max(0, Math.floor(totalSeconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

interface Subscribable<T> {
  listen: (handler: (event: { payload: T }) => void) => Promise<() => void>;
}

/** Subscribes to a typed event for the life of the component. The handler may change freely. */
export function useEvent<T>(event: Subscribable<T>, handler: (payload: T) => void): void {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void event
      .listen((e) => latest.current(e.payload))
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
    // `event` is a module-level object from the bindings and never changes.
  }, [event]);
}

export interface RecordingNow {
  active: boolean;
  title: string;
  /** Milliseconds already recorded when this was read (for a start-time chip). */
  elapsedMs: number;
  /** What records (Meeting, InPerson, ...); null when nothing does. */
  kind: SessionKind | null;
}

/** Whether a recording runs, from Rust: read once, then kept in step by `RecordingChanged`. */
export function useRecordingNow(): RecordingNow | null {
  const [state, setState] = useState<RecordingNow | null>(null);
  useEffect(() => {
    let cancelled = false;
    void commands.recordingStatus().then((s) => {
      if (!cancelled) {
        // An event that arrived first is newer than this read.
        setState((prev) => prev ?? { active: s.active, title: s.title ?? "", elapsedMs: s.elapsed_ms, kind: s.kind ?? null });
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);
  useEvent(events.recordingChanged, (p) =>
    setState({ active: p.active, title: p.title ?? "", elapsedMs: 0, kind: p.kind ?? null }),
  );
  return state;
}
