import { useCallback, useEffect, useState } from "react";
import { commands, events, type PipelineUpdate, type Stage } from "../bindings";
import { useEvent } from "../notepad/hooks";
import { followMove } from "../shared/useNotes";
import { describeError } from "./useRecorder";

/** Stages that wait for the user (a result, an error, or a missing model) rather than progress. */
export function isSettled(stage: Stage): boolean {
  return (
    stage.stage === "Done" ||
    stage.stage === "Failed" ||
    stage.stage === "Cancelled" ||
    stage.stage === "ModelMissing"
  );
}

export interface PipelineView {
  /** The latest job update, or null before any recording was processed. */
  update: PipelineUpdate | null;
  /** True after "Start new recording" or "Done": the job screen is hidden. */
  dismissed: boolean;
  error: string | null;
  cancel: () => Promise<void>;
  reprocess: () => Promise<void>;
  dismiss: () => void;
  /** Bring the job screen back (called right after Stop). */
  show: () => void;
}

/** The pipeline lives in Rust; this hook mirrors its latest update for the popover. */
export function usePipeline(): PipelineView {
  const [update, setUpdate] = useState<PipelineUpdate | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void events.pipelineUpdate
      .listen((e) => {
        setUpdate(e.payload);
        // A result or a problem is worth showing again even if the screen was dismissed.
        if (isSettled(e.payload.stage)) setDismissed(false);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    // The popover webview can be re-created: resync. An old finished job stays hidden.
    void commands.pipelineStatus().then((u) => {
      if (cancelled || !u) return;
      setUpdate((prev) => prev ?? u);
      if (isSettled(u.stage)) setDismissed(true);
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  useEvent(events.noteMoved, (moved) =>
    setUpdate((u) =>
      u?.stage.stage === "Done" ? { ...u, stage: { ...u.stage, note_path: followMove(u.stage.note_path, moved) } } : u,
    ),
  );

  const cancel = useCallback(async () => {
    await commands.cancelPipeline();
  }, []);

  const reprocess = useCallback(async () => {
    if (!update) return;
    setError(null);
    try {
      await commands.reprocess(update.me_path, update.them_path, update.title);
    } catch (e) {
      setError(describeError(e));
    }
  }, [update]);

  const dismiss = useCallback(() => setDismissed(true), []);
  const show = useCallback(() => setDismissed(false), []);

  return { update, dismissed, error, cancel, reprocess, dismiss, show };
}
