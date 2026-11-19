import { useState } from "react";
import type { Language, Summarizer } from "../bindings";
import { useSettings } from "../shared/useSettings";
import { describeError } from "./useRecorder";

const LANGUAGES: readonly { value: Language; text: string }[] = [
  { value: "Sr", text: "SR" },
  { value: "En", text: "EN" },
  { value: "Auto", text: "Auto" },
];

const ENGINES: readonly { value: Summarizer; text: string }[] = [
  { value: "Claude", text: "Claude" },
  { value: "Ollama", text: "Local" },
];

function Toggle<T extends string>(props: {
  label: string;
  value: T | undefined;
  options: readonly { value: T; text: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div className="quick__col">
      <span className="field__label">{props.label}</span>
      <div className="quick__seg" role="group" aria-label={props.label}>
        {props.options.map((o) => (
          <button
            key={o.value}
            className={o.value === props.value ? "quick__btn quick__btn--on" : "quick__btn"}
            aria-pressed={o.value === props.value}
            disabled={props.value === undefined}
            onClick={() => props.onChange(o.value)}
          >
            {o.text}
          </button>
        ))}
      </div>
    </div>
  );
}

/** Language and summary engine for the next note: the same settings the Settings window edits. */
export function QuickSettings() {
  const { settings, save } = useSettings();
  const [error, setError] = useState<string | null>(null);

  const change = async (patch: { language: Language } | { summarizer: Summarizer }) => {
    setError(null);
    try {
      await save(patch);
    } catch (e) {
      setError(describeError(e));
    }
  };

  return (
    <>
      <div className="quick">
        <Toggle
          label="Language"
          value={settings?.language}
          options={LANGUAGES}
          onChange={(language) => void change({ language })}
        />
        <Toggle
          label="Summary"
          value={settings?.summarizer}
          options={ENGINES}
          onChange={(summarizer) => void change({ summarizer })}
        />
      </div>
      {error && <p className="popover__error">{error}</p>}
    </>
  );
}
