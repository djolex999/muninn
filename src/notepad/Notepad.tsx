import { useEffect, useRef, useState } from "react";
import { commands, events, type PipelineUpdate } from "../bindings";
import { followMove } from "../shared/useNotes";
import { useEvent, useRecordingNow } from "./hooks";
import { LivePad } from "./LivePad";
import { NoteDoc } from "./NoteDoc";
import "./notepad.css";

function stageText(update: PipelineUpdate | null): string {
  if (update === null) return "Saving the audio…";
  const s = update.stage;
  switch (s.stage) {
    case "AudioSaved":
      return "Audio saved";
    case "Transcribing":
      return `Transcribing ${s.percent}%`;
    case "Summarizing":
      return "Summarizing…";
    case "WritingNote":
      return "Writing the note…";
    case "Done":
      return "Note ready";
    case "Failed":
      return `Could not make the note: ${s.message}`;
    case "Cancelled":
      return "Processing was cancelled. The audio is kept; process it again from the popover.";
    case "ModelMissing":
      return "The transcription model is not downloaded yet. The audio is kept; download it from the popover.";
  }
}

/**
 * One window, two modes. LIVE: a recording runs and the user types. NOTE: a finished note is
 * shown as a document. Between them, after Stop, the pipeline stage is shown until the note is
 * ready, then the window switches to that note.
 */
export function Notepad() {
  const rec = useRecordingNow();
  const [notePath, setNotePath] = useState<string | null>(null);
  const [watching, setWatching] = useState(false);
  const [update, setUpdate] = useState<PipelineUpdate | null>(null);
  const wasActive = useRef(false);
  const watchingRef = useRef(false);
  watchingRef.current = watching;
  /** Highest job id seen before the recording ended: the job of this recording is a later one. */
  const baseline = useRef(0);

  // What the popover asked for: read at start (the window may have been created by the ask),
  // then follow `NotepadRequested`. No path means the live recording.
  useEffect(() => {
    let cancelled = false;
    void commands.takePendingNotepad().then((p) => {
      if (!cancelled && p !== null) setNotePath(p);
    });
    void commands.pipelineStatus().then((u) => {
      if (!cancelled && u !== null) baseline.current = Math.max(baseline.current, u.job_id);
    });
    return () => {
      cancelled = true;
    };
  }, []);
  useEvent(events.notepadRequested, (p) => setNotePath(p.path));
  useEvent(events.noteMoved, (moved) => setNotePath((path) => path && followMove(path, moved)));

  // A recording that ends while this window shows it hands over to the pipeline stage.
  useEffect(() => {
    if (rec === null) return;
    if (rec.active) {
      wasActive.current = true;
      // A recording wins: a note that was open (or asked for) must not hide the live pad.
      setNotePath(null);
    } else if (wasActive.current) {
      wasActive.current = false;
      setNotePath(null);
      setUpdate(null);
      setWatching(true);
    }
  }, [rec]);

  useEvent(events.pipelineUpdate, (u) => {
    if (!watchingRef.current) {
      baseline.current = Math.max(baseline.current, u.job_id);
      return;
    }
    if (u.job_id <= baseline.current) return;
    setUpdate(u);
    if (u.stage.stage === "Done") {
      baseline.current = u.job_id;
      setWatching(false);
      setNotePath(u.stage.note_path);
    }
  });

  if (rec?.active) return <LivePad title={rec.title} />;
  if (notePath !== null) return <NoteDoc key={notePath} path={notePath} />;
  if (watching) {
    return (
      <div className="np np--center">
        <h1 className="np-title">Making your notes</h1>
        <p className="np-stage" role="status">
          {stageText(update)}
        </p>
        <p className="np-hint">Your lines are saved. This window shows the note when it is ready.</p>
      </div>
    );
  }
  return (
    <div className="np np--center">
      <p className="np-empty">
        {rec === null ? "Loading…" : "No recording is running. Open a note from Meetings, or start a recording."}
      </p>
    </div>
  );
}
