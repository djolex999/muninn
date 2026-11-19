import { useCallback, useEffect, useState } from "react";
import { commands, events, type MomentSaved, type WatchStatus } from "../bindings";
import { describeError } from "./useRecorder";

const POLL_MS = 1000;

/** Watch mode lives in Rust (the buffer too); this mirrors its status and the last saved moment. */
export function useWatch() {
  const [status, setStatus] = useState<WatchStatus | null>(null);
  const [saved, setSaved] = useState<MomentSaved | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const poll = () =>
      void commands.watchStatus().then((s) => {
        if (!cancelled) setStatus(s);
      });
    poll();
    const timer = window.setInterval(poll, POLL_MS);
    // A moment saved with the shortcut shows up here too.
    let unlisten: (() => void) | undefined;
    void events.momentSaved
      .listen((e) => {
        setSaved(e.payload);
        setError(null);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      unlisten?.();
    };
  }, []);

  const setOn = useCallback(async (on: boolean) => {
    setError(null);
    try {
      setStatus(await commands.setWatchMode(on));
    } catch (e) {
      setError(describeError(e));
    }
  }, []);

  const save = useCallback(async () => {
    setError(null);
    setSaving(true);
    try {
      setSaved(await commands.saveMoment());
    } catch (e) {
      setError(describeError(e));
    } finally {
      setSaving(false);
    }
  }, []);

  const clearSaved = useCallback(() => setSaved(null), []);

  return { status, saved, saving, error, setOn, save, clearSaved };
}
