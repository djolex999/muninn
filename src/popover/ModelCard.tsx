import type { ModelsView } from "./useModels";

function megabytes(bytes: number): string {
  return Math.round(bytes / 1_000_000).toString();
}

/** True once both model files are on disk. */
export function modelsReady(models: ModelsView): boolean {
  return !!models.status && models.status.turbo_present && models.status.vad_present;
}

/** Download card for the Whisper and VAD models; renders nothing when they are present. */
export function ModelCard({ models, text }: { models: ModelsView; text: string }) {
  if (!models.status || modelsReady(models)) return null;
  return (
    <div className="modelcard">
      <p className="modelcard__text">{text}</p>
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
  );
}
