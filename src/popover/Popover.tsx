import { Meter } from "./Meter";
import { useModels } from "./useModels";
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

function megabytes(bytes: number): string {
  return Math.round(bytes / 1_000_000).toString();
}

export function Popover() {
  const r = useRecorder();
  const models = useModels();
  const recording = r.phase === "recording" || r.phase === "stopping";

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
              onClick={() => void r.stop()}
              disabled={r.phase === "stopping"}
            >
              <span className="btn__square" aria-hidden="true" />
              {r.phase === "stopping" ? "Saving…" : "Stop"}
            </button>
            <button
              className="btn btn--ghost btn--danger"
              onClick={() => void r.discard()}
              disabled={r.phase === "stopping"}
            >
              Discard
            </button>
            <p className="popover__hint">
              Audio stays on this Mac. Wear headphones so your mic hears only you.
            </p>
          </div>
        </>
      )}

      {!recording && r.phase !== "done" && (
        <div className="popover__form">
          {models.status && (!models.status.turbo_present || !models.status.vad_present) && (
            <div className="modelcard">
              <p className="modelcard__text">
                Transcription model not downloaded (1.6 GB). Recording works without it.
              </p>
              {models.downloading ? (
                <>
                  <div
                    className="modelcard__bar"
                    role="progressbar"
                    aria-label="Model download progress"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={Math.round(models.fraction * 100)}
                  >
                    <div
                      className="modelcard__fill"
                      style={{ width: `${(models.fraction * 100).toFixed(1)}%` }}
                    />
                  </div>
                  <div className="modelcard__row">
                    <span className="modelcard__meta">
                      {megabytes(models.downloadedBytes)} / {megabytes(models.totalBytes)} MB
                    </span>
                    <button className="modelcard__link" onClick={() => void models.cancel()}>
                      Cancel
                    </button>
                  </div>
                </>
              ) : (
                <button className="btn btn--ghost" onClick={() => void models.download()}>
                  Download model
                </button>
              )}
              {models.error && <p className="popover__error">{models.error}</p>}
            </div>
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

      {r.phase === "done" && r.result && (
        <div className="popover__form">
          <h1 className="popover__done">Saved</h1>
          <pre className="popover__report">
            {`${r.result.title} · ${formatClock(r.result.duration_ms)}\n` +
              `Me: ${seconds(r.result.me_frames)} · gaps ${r.result.me_gaps}\n` +
              `Others: ${seconds(r.result.them_frames)} · gaps ${r.result.them_gaps}\n` +
              `xruns ${r.result.xruns}\n` +
              `Mic: ${r.result.mic_device} · ${r.result.mic_channels} ch · peaks ${r.result.mic_channel_peaks
                .map((p) => (p ?? 0).toFixed(3))
                .join(" / ")}\n${r.result.me_path}\n${r.result.them_path}`}
          </pre>
          <button className="btn btn--ghost" onClick={r.reset}>
            Done
          </button>
        </div>
      )}
    </div>
  );
}
