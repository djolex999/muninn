import { useEffect, useState } from "react";
import { commands, type PipelineUpdate, type RecordingResult } from "../bindings";
import { shortcutGlyphs } from "../settings/shortcut";
import { THIS_COMPUTER } from "../shared/platform";
import { useSettings } from "../shared/useSettings";
import { ClipScreen, IdeaScreen } from "./Idea";
import { ConsentRefused, InPersonScreen, useInPerson, usePendingInPerson } from "./InPerson";
import { Meter } from "./Meter";
import { ModelCard, VoiceModelsCard } from "./ModelCard";
import { MomentPanel, WatchRow } from "./Moment";
import { Processing } from "./Processing";
import { QuickSettings } from "./QuickSettings";
import { NextBrief, Recent } from "./Recent";
import { useModels } from "./useModels";
import { isSettled, usePipeline } from "./usePipeline";
import { useRecorder } from "./useRecorder";
import { useWatch } from "./useWatch";
import "./popover.css";

function formatClock(ms: number): string {
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function seconds(frames: number): string {
  return `${(frames / 16000).toFixed(1)} s`;
}

function formatReport(r: RecordingResult): string {
  return (
    `${r.title} · ${formatClock(r.duration_ms)}\n` +
    `Me: ${seconds(r.me_frames)} · gaps ${r.me_gaps}\n` +
    `Others: ${seconds(r.them_frames)} · gaps ${r.them_gaps}\n` +
    `xruns ${r.xruns}\n` +
    `Mic: ${r.mic_device} · ${r.mic_channels} ch · peaks ${r.mic_channel_peaks
      .map((p) => (p ?? 0).toFixed(3))
      .join(" / ")}\n${r.me_path}\n${r.them_path}`
  );
}

/** Shown for the instant between Stop and the pipeline's first event. */
function savedUpdate(r: RecordingResult): PipelineUpdate {
  return {
    job_id: 0,
    title: r.title,
    duration_ms: r.duration_ms,
    me_path: r.me_path,
    them_path: r.them_path,
    stage: { stage: "AudioSaved" },
  };
}

export function Popover() {
  const r = useRecorder();
  const models = useModels();
  const pipe = usePipeline();
  const watch = useWatch();
  const { settings } = useSettings();
  const inPerson = useInPerson();
  usePendingInPerson(r.setTitle);
  /** The newest job id when the voice comment started: a job after it is that comment. */
  const [commentAfter, setCommentAfter] = useState<number | null>(null);
  const recording = r.phase === "recording" || r.phase === "stopping";
  const kind = r.kind ?? "Meeting";
  /** Discard deletes the audio and makes no note, so it asks first; the recording keeps running meanwhile. */
  const [confirmingDiscard, setConfirmingDiscard] = useState(false);
  useEffect(() => {
    if (!recording) setConfirmingDiscard(false);
  }, [recording]);
  const askDiscard = () => setConfirmingDiscard(true);
  const live = recording && !confirmingDiscard;

  // The job screen follows the pipeline. Right after Stop its first event may not have arrived.
  const justStopped = r.phase === "done" && r.result;
  const matching =
    pipe.update && (!justStopped || pipe.update.me_path === justStopped.me_path)
      ? pipe.update
      : null;
  const job = matching ?? (justStopped ? savedUpdate(justStopped) : null);
  // A saved moment and its voice comment report in the moment panel, not on the job screen.
  const momentJob = watch.saved !== null && job !== null && job.job_id === watch.saved.job_id;
  const commentJob = commentAfter !== null && job !== null && job.job_id > commentAfter;
  // An in-person recording that Rust threw away (no yes heard) shows the refusal, not a job.
  const refusal = recording ? null : inPerson.refusal;
  const showJob =
    !recording && job !== null && !pipe.dismissed && !momentJob && !commentJob && refusal === null;
  const idle = !recording && !showJob && refusal === null;
  const report =
    r.result && r.result.kind === "Meeting" && job && r.result.me_path === job.me_path
      ? formatReport(r.result)
      : null;
  const momentUpdate = watch.saved && pipe.update?.job_id === watch.saved.job_id ? pipe.update : null;
  const commentUpdate =
    commentAfter !== null && pipe.update && pipe.update.job_id > commentAfter ? pipe.update : null;

  const onVoiceComment = (notePath: string) => {
    setCommentAfter(pipe.update?.job_id ?? 0);
    void r.startVoiceComment(notePath);
  };
  const onCloseMoment = () => {
    watch.clearSaved();
    setCommentAfter(null);
  };

  const onStop = async () => {
    await r.stop();
    pipe.show();
  };
  const onNewRecording = () => {
    pipe.dismiss();
    r.reset();
  };
  const onClose = () => {
    pipe.dismiss();
    r.reset();
  };

  return (
    <div className="popover">
      <header className="popover__head">
        {recording ? (
          <>
            <span className="popover__dot" aria-hidden="true" />
            <span className="popover__state">
              {kind === "Idea"
                ? "Idea"
                : kind === "Clip"
                  ? "Voice comment"
                  : kind === "InPerson"
                    ? "Recording in person"
                    : "Recording"}
            </span>
            <span className="popover__title">
              {kind === "Idea" || kind === "Clip" ? "mic only" : r.title}
            </span>
          </>
        ) : (
          <>
            <span className="popover__logo" aria-hidden="true" />
            <span className="popover__name">Muninn</span>
          </>
        )}
      </header>

      {live && kind === "Idea" && (
        <IdeaScreen
          levels={r.levels}
          micDevice={r.micDevice}
          clock={formatClock(r.levels.elapsed_ms)}
          stopping={r.phase === "stopping"}
          onStop={() => void onStop()}
          onDiscard={askDiscard}
        />
      )}

      {live && kind === "InPerson" && (
        <InPersonScreen
          levels={r.levels}
          micDevice={r.micDevice}
          clock={formatClock(r.levels.elapsed_ms)}
          stopping={r.phase === "stopping"}
          inPerson={inPerson}
          onStop={() => void onStop()}
          onDiscard={askDiscard}
        />
      )}

      {recording && confirmingDiscard && (
        <div className="popover__confirm" role="alertdialog" aria-label="Discard this recording?">
          <p className="popover__confirm-title">Discard this recording?</p>
          <p className="popover__hint">The audio is deleted and no note is made. It is still recording until you choose.</p>
          <div className="popover__actions">
            <button className="btn btn--ghost" onClick={() => setConfirmingDiscard(false)} autoFocus>
              Keep recording
            </button>
            <button
              className="btn btn--ghost btn--danger"
              onClick={() => {
                setConfirmingDiscard(false);
                void r.discard();
              }}
            >
              Discard
            </button>
          </div>
        </div>
      )}

      {refusal !== null && (
        <>
          <ConsentRefused
            consent={refusal}
            starting={r.phase === "starting"}
            onStartAgain={() => void r.startInPerson()}
            onClose={() => {
              inPerson.dismissRefusal();
              onClose();
            }}
          />
          {r.error && <p className="popover__error">{r.error}</p>}
        </>
      )}

      {live && kind === "Clip" && (
        <ClipScreen
          levels={r.levels}
          micDevice={r.micDevice}
          stopping={r.phase === "stopping"}
          onStop={() => void r.stop()}
          onDiscard={askDiscard}
        />
      )}

      {live && kind === "Meeting" && (
        <>
          <div className="popover__clock">
            <span className="popover__time">{formatClock(r.levels.elapsed_ms)}</span>
          </div>
          <div className="popover__meters">
            <Meter
              label="Me"
              device={r.micDevice}
              peak={r.levels.me_peak}
              idleMs={r.levels.me_idle_ms}
              elapsedMs={r.levels.elapsed_ms}
            />
            <Meter
              label="Others"
              device="System audio"
              peak={r.levels.them_peak}
              idleMs={r.levels.them_idle_ms}
            />
          </div>
          <div className="popover__actions">
            <button
              className="btn btn--stop"
              onClick={() => void onStop()}
              disabled={r.phase === "stopping"}
            >
              <span className="btn__square" aria-hidden="true" />
              {r.phase === "stopping" ? "Saving…" : "Stop"}
            </button>
            <button className="btn btn--ghost" onClick={() => void commands.openNotepad(null)}>
              Open notepad
            </button>
            <button className="btn btn--ghost" onClick={() => void commands.openWindow("huginn")}>
              Ask Huginn
            </button>
            <button
              className="btn btn--ghost btn--danger"
              onClick={askDiscard}
              disabled={r.phase === "stopping"}
            >
              Discard
            </button>
            {r.warning && <p className="popover__error">{r.warning}</p>}
            <p className="popover__hint">
              Audio stays on {THIS_COMPUTER}. Wear headphones so your mic hears only you.
            </p>
          </div>
        </>
      )}

      {showJob && job && (
        <Processing
          update={job}
          models={models}
          report={report}
          error={pipe.error}
          onNewRecording={onNewRecording}
          onOpenNote={(path) => void commands.openNotepad(path)}
          onCancel={() => void pipe.cancel()}
          onReprocess={() => void pipe.reprocess()}
          onClose={onClose}
        />
      )}

      {idle && (
        <div className="popover__form">
          {watch.saved && (
            <MomentPanel
              saved={watch.saved}
              update={momentUpdate}
              comment={commentUpdate}
              commentDisabled={r.phase === "starting"}
              onVoiceComment={onVoiceComment}
              onClose={onCloseMoment}
            />
          )}
          <ModelCard
            models={models}
            text="Transcription model not downloaded (1.6 GB). Recording works without it."
          />
          {settings?.separate_voices && (
            <VoiceModelsCard
              models={models}
              text="Speaker models not downloaded (33 MB). Needed to tell the other people on the call apart."
            />
          )}
          {pipe.update && !isSettled(pipe.update.stage) && (
            <p className="popover__hint">Making notes for “{pipe.update.title}” in the background…</p>
          )}
          <label className="field">
            <span className="field__label">Meeting title</span>
            <input
              className="field__input"
              type="text"
              value={r.title}
              placeholder="Meeting"
              onChange={(e) => r.setTitle(e.target.value)}
            />
          </label>
          <QuickSettings />
          <button
            className="btn btn--record"
            onClick={() => void r.start()}
            disabled={r.phase === "starting"}
          >
            <span className="btn__dot" aria-hidden="true" />
            {r.phase === "starting" ? "Starting…" : "Start recording"}
          </button>
          <button
            className="btn btn--ghost"
            onClick={() => void r.startIdea()}
            disabled={r.phase === "starting"}
          >
            Record idea
            {settings && <kbd className="btn__kbd btn__kbd--dark">{shortcutGlyphs(settings.idea_shortcut)}</kbd>}
          </button>
          <button
            className="btn btn--ghost"
            onClick={() => void r.startInPerson()}
            disabled={r.phase === "starting"}
          >
            Record in person
          </button>
          <WatchRow
            status={watch.status}
            saving={watch.saving}
            shortcut={settings?.moment_shortcut}
            error={watch.error}
            onToggle={(on) => void watch.setOn(on)}
            onSave={() => void watch.save()}
          />
          {r.error && <p className="popover__error">{r.error}</p>}
        </div>
      )}

      {idle && <NextBrief />}
      {idle && <Recent />}
    </div>
  );
}
