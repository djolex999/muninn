import { useQuery } from "@tanstack/react-query";
import { commands, type PipelineUpdate } from "../bindings";
import { ModelCard, modelsReady } from "./ModelCard";
import { THIS_COMPUTER } from "../shared/platform";
import type { ModelsView } from "./useModels";

type StepState = "done" | "active" | "pending";

/** Position of an in-progress stage; the step list shows what is done, running and waiting. */
function rank(update: PipelineUpdate): number {
  switch (update.stage.stage) {
    case "AudioSaved":
      return 0;
    case "Transcribing":
      return 1;
    case "Summarizing":
      return 2;
    case "WritingNote":
      return 3;
    default:
      return 4;
  }
}

function stepState(step: number, current: number): StepState {
  if (current > step) return "done";
  return current === step || (step === 1 && current === 0) ? "active" : "pending";
}

function labelClass(state: StepState): string {
  return `step__label step__label--${state}`;
}

function Icon({ state }: { state: StepState }) {
  return <span className={`step__icon step__icon--${state}`} aria-hidden="true" />;
}

function minutes(ms: number): string {
  return `${Math.max(1, Math.round(ms / 60000))} min`;
}

interface Props {
  update: PipelineUpdate;
  models: ModelsView;
  /** Recording details (mic, peaks, file paths) kept for diagnostics. */
  report: string | null;
  error: string | null;
  onNewRecording: () => void;
  /** Opens the finished note in the notepad window. */
  onOpenNote: (path: string) => void;
  onCancel: () => void;
  onReprocess: () => void;
  onClose: () => void;
}

export function Processing({
  update,
  models,
  report,
  error,
  onNewRecording,
  onOpenNote,
  onCancel,
  onReprocess,
  onClose,
}: Props) {
  const stage = update.stage;
  const donePath = stage.stage === "Done" ? stage.note_path : null;
  const voices = useQuery({
    queryKey: ["voice-cards", donePath],
    queryFn: () => commands.voiceCards(donePath ?? ""),
    enabled: donePath !== null,
  });
  const unnamed = voices.data?.cards.length ?? 0;
  const subtitle = `${update.title} · ${minutes(update.duration_ms)}`;
  const details = report && (
    <details className="job__details">
      <summary>Recording details</summary>
      <pre className="popover__report">{report}</pre>
    </details>
  );

  if (stage.stage === "Done") {
    return (
      <div className="job">
        <div className="job__head">
          <span className="job__sub">{subtitle}</span>
          <h1 className="popover__done">Note ready</h1>
        </div>
        <p className="job__path">{stage.note_path}</p>
        {unnamed > 0 && (
          <p className="job__path">
            {unnamed} {unnamed === 1 ? "voice" : "voices"} to name: open the note.
          </p>
        )}
        {details}
        <div className="job__actions">
          <button className="btn btn--ghost job__grow" onClick={() => onOpenNote(stage.note_path)}>
            Open note
          </button>
          <button className="btn btn--ghost" onClick={onNewRecording}>
            Start new recording
          </button>
          <button className="btn btn--ghost" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    );
  }

  if (stage.stage === "Failed" || stage.stage === "Cancelled" || stage.stage === "ModelMissing") {
    const ready = modelsReady(models);
    const title =
      stage.stage === "Failed"
        ? "Could not make the note"
        : stage.stage === "Cancelled"
          ? "Cancelled"
          : "Transcription model needed";
    const text =
      stage.stage === "Failed"
        ? stage.message
        : stage.stage === "Cancelled"
          ? "Processing was stopped."
          : "The model is not downloaded yet.";
    return (
      <div className="job">
        <div className="job__head">
          <span className="job__sub">{subtitle}</span>
          <h1 className="popover__done">{title}</h1>
        </div>
        <p className={stage.stage === "Failed" ? "popover__error" : "job__note"}>{text}</p>
        <p className="job__note">Your audio is saved and nothing was deleted:</p>
        <p className="job__path">
          {update.me_path}
          {"\n"}
          {update.them_path}
        </p>
        {stage.stage === "ModelMissing" && (
          <ModelCard models={models} text="Download the transcription model (574 MB), then process again." />
        )}
        {error && <p className="popover__error">{error}</p>}
        {details}
        <div className="job__actions">
          <button
            className="btn btn--ghost job__grow"
            onClick={onReprocess}
            disabled={stage.stage === "ModelMissing" && !ready}
          >
            Process again
          </button>
          <button className="btn btn--ghost" onClick={onNewRecording}>
            Start new recording
          </button>
        </div>
      </div>
    );
  }

  const current = rank(update);
  const percent = stage.stage === "Transcribing" ? stage.percent : 0;
  const transcribe = stepState(1, current);
  return (
    <div className="job">
      <div className="job__head">
        <span className="job__sub">{subtitle}</span>
        <h1 className="popover__done">Making your notes</h1>
      </div>
      <ol className="steps">
        <li className="step">
          <Icon state="done" />
          <span className="step__label">Audio saved</span>
          <span className="step__meta">2 tracks</span>
        </li>
        <li className="step step--tall">
          <div className="step__row">
            <Icon state={transcribe} />
            <span className={labelClass(transcribe)}>Transcribing on {THIS_COMPUTER}</span>
            {transcribe === "active" && <span className="step__meta">{percent}%</span>}
          </div>
          {transcribe === "active" && (
            <>
              <div
                className="job__bar"
                role="progressbar"
                aria-label="Transcription progress"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={percent}
              >
                <div className="job__fill" style={{ width: `${percent}%` }} />
              </div>
              <span className="step__sub">
                Whisper large-v3-turbo ·{" "}
                {stage.stage === "Transcribing"
                  ? stage.track === "Me"
                    ? "Me"
                    : stage.track === "Room"
                      ? "Room"
                      : "Others"
                  : "waiting to start"}
              </span>
            </>
          )}
        </li>
        <li className="step">
          <Icon state={stepState(2, current)} />
          <span className={labelClass(stepState(2, current))}>Summary</span>
        </li>
        <li className="step">
          <Icon state={stepState(3, current)} />
          <span className={labelClass(stepState(3, current))}>Writing the note</span>
        </li>
      </ol>
      <p className="job__info">
        You can close this. The note is written to your notes folder when it is done.
      </p>
      {details}
      <div className="job__actions">
        <button className="btn btn--ghost job__grow" onClick={onNewRecording}>
          Start new recording
        </button>
        <button className="btn btn--ghost" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </div>
  );
}
