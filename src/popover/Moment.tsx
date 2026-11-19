import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { commands, type MomentSaved, type PipelineUpdate, type WatchStatus } from "../bindings";
import { shortcutGlyphs } from "../settings/shortcut";
import { isSettled } from "./usePipeline";
import { describeError } from "./useRecorder";

// ---------- the switch row on the idle screen ----------

type WatchRowProps = {
  status: WatchStatus | null;
  saving: boolean;
  shortcut: string | undefined;
  error: string | null;
  onToggle: (on: boolean) => void;
  onSave: () => void;
};

/** "Watch mode": the last N seconds of system audio, kept in memory only. */
export function WatchRow({ status, saving, shortcut, error, onToggle, onSave }: WatchRowProps) {
  const on = status?.on ?? false;
  const paused = status?.suspended ?? false;
  const seconds = status?.seconds ?? 90;
  return (
    <div className="watch">
      <div className="watch__row">
        <span className="watch__text">
          <span className="watch__label">Watch mode</span>
          <span className="watch__hint">
            {paused
              ? "Paused while a meeting is recorded"
              : on
                ? `Last ${seconds} s of system audio, in memory only (${status?.buffered_s ?? 0} s so far)`
                : `Keeps the last ${seconds} s of system audio in memory, only while on`}
          </span>
        </span>
        <input
          className="watch__switch"
          type="checkbox"
          role="switch"
          aria-label="Watch mode"
          checked={on}
          disabled={status === null}
          onChange={(e) => onToggle(e.target.checked)}
        />
      </div>
      {on && !paused && (
        <button className="btn btn--ghost" onClick={onSave} disabled={saving}>
          {saving ? "Saving…" : "Save moment"}
          {shortcut && <kbd className="btn__kbd btn__kbd--dark">{shortcutGlyphs(shortcut)}</kbd>}
        </button>
      )}
      {error && <p className="popover__error">{error}</p>}
    </div>
  );
}

// ---------- the "Moment saved" panel ----------

/** The note text without the picture embed and the source line (the panel shows those itself). */
export function momentText(summaryMd: string): string {
  return summaryMd
    .split("\n")
    .filter((l) => !l.startsWith("![[") && !l.startsWith("Izvor: "))
    .map((l) => (l.trim() === "## Moj glas" ? "My voice:" : l))
    .join("\n")
    .trim();
}

type PanelProps = {
  saved: MomentSaved;
  /** The update of the moment's own job (null until the first one arrives). */
  update: PipelineUpdate | null;
  /** The update of a voice comment job for this moment, if one was started. */
  comment: PipelineUpdate | null;
  commentDisabled: boolean;
  onVoiceComment: (notePath: string) => void;
  onClose: () => void;
};

export function MomentPanel({ saved, update, comment, commentDisabled, onVoiceComment, onClose }: PanelProps) {
  const client = useQueryClient();
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const notePath = update?.stage.stage === "Done" ? update.stage.note_path : null;
  const failed = update?.stage.stage === "Failed" ? update.stage.message : null;
  // A finished voice comment changes the note: read it again.
  const commentDone = comment?.stage.stage === "Done" ? comment.stage.note_path : null;

  const thumb = useQuery({
    queryKey: ["moment-thumb", saved.screenshot],
    queryFn: () => commands.momentThumbnail(saved.screenshot ?? ""),
    enabled: saved.screenshot !== null,
    staleTime: Infinity,
    retry: false,
  });
  const note = useQuery({
    queryKey: ["moment-note", notePath, commentDone],
    queryFn: () => commands.getNote(notePath ?? ""),
    enabled: notePath !== null,
    retry: false,
  });

  useEffect(() => setConfirming(false), [notePath]);

  const remove = async () => {
    if (!notePath) return;
    setError(null);
    try {
      await commands.deleteMoment(notePath, saved.wav_path);
      void client.invalidateQueries({ queryKey: ["notes"] });
      onClose();
    } catch (e) {
      setError(describeError(e));
      setConfirming(false);
    }
  };

  const source = [saved.app, saved.url].filter((x): x is string => !!x).join(" · ");
  const commenting = comment !== null && !isSettled(comment.stage);
  const status = failed
    ? `Could not make the note: ${failed}`
    : !notePath
      ? update?.stage.stage === "Transcribing"
        ? `Transcribing… ${update.stage.percent}%`
        : "Making the note…"
      : null;

  return (
    <div className="moment">
      <div className="moment__head">
        <span className="moment__title">Moment saved</span>
        <span className="moment__when">just now · {saved.seconds} s</span>
        <button className="moment__close" aria-label="Dismiss" onClick={onClose}>
          ×
        </button>
      </div>
      {thumb.data && <img className="moment__thumb" src={thumb.data} alt="" />}
      <span className="moment__name">{saved.title}</span>
      {source && <span className="moment__source">{source}</span>}
      {status && <p className={failed ? "popover__error" : "moment__text moment__text--wait"}>{status}</p>}
      {note.data && <p className="moment__text">{momentText(note.data.summary_md)}</p>}
      {commenting && <p className="moment__text moment__text--wait">Adding your comment…</p>}
      {comment?.stage.stage === "Failed" && (
        <p className="popover__error">Could not add the comment: {comment.stage.message}</p>
      )}
      {error && <p className="popover__error">{error}</p>}
      {notePath && (
        <div className="moment__actions">
          <button className="btn btn--ghost" onClick={() => void commands.openInObsidian(notePath)}>
            Open note
          </button>
          <button
            className="btn btn--ghost"
            onClick={() => onVoiceComment(notePath)}
            disabled={commentDisabled || commenting}
          >
            Add a voice comment
          </button>
          {confirming ? (
            <button className="btn btn--ghost btn--danger" onClick={() => void remove()}>
              Delete note, picture and audio?
            </button>
          ) : (
            <button className="btn btn--ghost btn--danger" onClick={() => setConfirming(true)}>
              Delete
            </button>
          )}
        </div>
      )}
    </div>
  );
}
