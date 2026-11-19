import { commands, type PipelineUpdate, type RecordingResult } from "../bindings";
import { Meter } from "./Meter";
import { ModelCard } from "./ModelCard";
import { Processing } from "./Processing";
import { QuickSettings } from "./QuickSettings";
import { Recent } from "./Recent";
import { useModels } from "./useModels";
import { isSettled, usePipeline } from "./usePipeline";
import { useRecorder } from "./useRecorder";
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
  const recording = r.phase === "recording" || r.phase === "stopping";

  // The job screen follows the pipeline. Right after Stop its first event may not have arrived.
  const justStopped = r.phase === "done" && r.result;
  const matching =
    pipe.update && (!justStopped || pipe.update.me_path === justStopped.me_path)
      ? pipe.update
      : null;
  const job = matching ?? (justStopped ? savedUpdate(justStopped) : null);
  const showJob = !recording && job !== null && !pipe.dismissed;
  const report = r.result && job && r.result.me_path === job.me_path ? formatReport(r.result) : null;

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
            <span className="popover__state">Recording</span>
            <span className="popover__title">{r.title}</span>
          </>
        ) : (
          <>
            <span className="popover__logo" aria-hidden="true" />
            <span className="popover__name">Muninn</span>
          </>
        )}
      </header>

      {recording && (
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
            <button
              className="btn btn--ghost btn--danger"
              onClick={() => void r.discard()}
              disabled={r.phase === "stopping"}
            >
              Discard
            </button>
            {r.warning && <p className="popover__error">{r.warning}</p>}
            <p className="popover__hint">
              Audio stays on this Mac. Wear headphones so your mic hears only you.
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

      {!recording && !showJob && (
        <div className="popover__form">
          <ModelCard
            models={models}
            text="Transcription model not downloaded (1.6 GB). Recording works without it."
          />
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
          {r.error && <p className="popover__error">{r.error}</p>}
        </div>
      )}

      {!recording && !showJob && <Recent />}
    </div>
  );
}
