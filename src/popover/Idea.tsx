import type { Levels } from "../bindings";
import { shortcutGlyphs } from "../settings/shortcut";
import { useSettings } from "../shared/useSettings";
import { Meter } from "./Meter";

/** The sections Muninn shapes an idea into (the headings of the note). */
const SECTIONS = ["What", "Who pays", "How they find it", "Fits which product", "Next step"];

/** A voice comment stops itself after this long (the same number as `CLIP_SECONDS` in Rust). */
const CLIP_SECONDS = 10;

type Common = {
  levels: Levels;
  micDevice: string;
  stopping: boolean;
  onStop: () => void;
  onDiscard: () => void;
};

/** Idea mode: the mic only. Whisper runs after Stop, so there is no live transcript. */
export function IdeaScreen({ levels, micDevice, stopping, onStop, onDiscard, clock }: Common & { clock: string }) {
  const { settings } = useSettings();
  return (
    <>
      <div className="popover__clock">
        <span className="popover__time">{clock}</span>
      </div>
      <div className="popover__meters">
        <Meter label="Me" device={micDevice} peak={levels.me_peak} idleMs={levels.me_idle_ms} elapsedMs={levels.elapsed_ms} />
      </div>
      <div className="idea__shape">
        <span className="field__label">Muninn will shape it into</span>
        <div className="idea__chips">
          {SECTIONS.map((s) => (
            <span key={s} className="idea__chip">
              {s}
            </span>
          ))}
        </div>
      </div>
      <div className="popover__actions">
        <button className="btn btn--stop" onClick={onStop} disabled={stopping}>
          <span className="btn__square" aria-hidden="true" />
          {stopping ? "Saving…" : "Stop and shape idea"}
          {settings && <kbd className="btn__kbd">{shortcutGlyphs(settings.idea_shortcut)}</kbd>}
        </button>
        <button className="btn btn--ghost btn--danger" onClick={onDiscard} disabled={stopping}>
          Discard
        </button>
        {settings && (
          <p className="popover__hint idea__folder" title={`${settings.notes_folder}/Ideas`}>
            Saved to {settings.notes_folder}/Ideas
          </p>
        )}
      </div>
    </>
  );
}

/** The 10 second voice comment for a saved moment. */
export function ClipScreen({ levels, micDevice, stopping, onStop, onDiscard }: Common) {
  const left = Math.max(0, CLIP_SECONDS - Math.floor(levels.elapsed_ms / 1000));
  return (
    <>
      <div className="popover__clock">
        <span className="popover__time">0:{String(left).padStart(2, "0")}</span>
      </div>
      <div className="popover__meters">
        <Meter label="Me" device={micDevice} peak={levels.me_peak} idleMs={levels.me_idle_ms} elapsedMs={levels.elapsed_ms} />
      </div>
      <div className="popover__actions">
        <button className="btn btn--stop" onClick={onStop} disabled={stopping}>
          <span className="btn__square" aria-hidden="true" />
          {stopping ? "Saving…" : "Stop"}
        </button>
        <button className="btn btn--ghost btn--danger" onClick={onDiscard} disabled={stopping}>
          Discard
        </button>
        <p className="popover__hint">Stops by itself after {CLIP_SECONDS} s. Added to the moment note.</p>
      </div>
    </>
  );
}
