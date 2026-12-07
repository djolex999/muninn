import { useEffect, useRef, useState } from "react";
import {
  commands,
  type Language,
  type PrivacyPane,
  type Settings_Serialize,
  type Summarizer,
} from "../bindings";
import { ModelCard, modelsReady } from "../popover/ModelCard";
import { describeError } from "../popover/useRecorder";
import { useModels } from "../popover/useModels";
import { useSettings } from "../shared/useSettings";
import { CALL_TYPES, MAX_CALL_TYPES } from "./call-types";
import "../popover/popover.css";
import "../settings/settings.css";
import "./onboarding.css";

type SaveSettings = (patch: Partial<Settings_Serialize>) => Promise<Settings_Serialize>;
type Pending = "save" | "skip" | "finish" | null;
type KeyTest = "ok" | "failed" | null;

const STEP_LABELS = ["Welcome", "You", "Privacy", "Access", "Done"] as const;
const STEP_TITLES = [
  "Welcome to Muninn",
  "A little about you",
  "Privacy and engine",
  "Let Muninn listen",
  "You're set.",
] as const;

const LANGUAGE_OPTIONS: readonly { value: Language; text: string }[] = [
  { value: "Auto", text: "Auto" },
  { value: "Sr", text: "Serbian" },
  { value: "En", text: "English" },
];

const LANGUAGE_TITLES: Record<Language, string> = {
  Auto: "Auto-detect",
  Sr: "Serbian",
  En: "English",
};

/** Fresh install: Serbian only for an `sr` browser language; hr/bs are ijekavian and stay Auto. */
function freshLanguage(): Language {
  return navigator.language.toLowerCase().startsWith("sr") ? "Sr" : "Auto";
}

function StepIndicator({ step }: { step: number }) {
  return (
    <ol className="ob-progress" aria-label="Setup steps">
      {STEP_LABELS.map((label, index) => {
        const state = index < step ? "done" : index === step ? "current" : "next";
        return (
          <li
            key={label}
            className={`ob-progress__item ob-progress__item--${state}`}
            aria-current={index === step ? "step" : undefined}
          >
            <span className="ob-progress__dot" aria-hidden="true">
              {index < step ? "✓" : index + 1}
            </span>
            <span className="ob-progress__label">{label}</span>
            {index < step && <span className="st-visually-hidden">completed</span>}
          </li>
        );
      })}
    </ol>
  );
}

function PermissionRow(props: {
  label: string;
  hint: string;
  badge: string;
  onOpen: () => void;
}) {
  return (
    <div className="ob-perm">
      <div className="ob-perm__text">
        <div className="ob-perm__head">
          <span className="ob-perm__label">{props.label}</span>
          <span className="st-badge">{props.badge}</span>
        </div>
        <span className="ob-hint">{props.hint}</span>
      </div>
      <button
        type="button"
        className="st-btn"
        aria-label={`Open ${props.label} settings`}
        onClick={props.onOpen}
      >
        Open settings
      </button>
    </div>
  );
}

export function Onboarding() {
  const { settings, error, save } = useSettings();

  if (error) {
    return (
      <div className="onboarding onboarding--center">
        <p className="ob-error" role="alert">
          {describeError(error)}
        </p>
      </div>
    );
  }

  if (!settings) {
    return (
      <div className="onboarding onboarding--center">
        <p className="ob-hint" role="status">
          Loading setup…
        </p>
      </div>
    );
  }

  return <OnboardingFlow initial={settings} save={save} />;
}

function OnboardingFlow({ initial, save }: { initial: Settings_Serialize; save: SaveSettings }) {
  const [step, setStep] = useState(0);
  const [callTypes, setCallTypes] = useState<string[]>(initial.call_types);
  const [name, setName] = useState(initial.user_name);
  const [language, setLanguage] = useState<Language>(() =>
    initial.onboarding_done ? initial.language : freshLanguage(),
  );
  const [folder, setFolder] = useState(initial.notes_folder);
  const [engine, setEngine] = useState<Summarizer>(initial.summarizer);
  const [pending, setPending] = useState<Pending>(null);
  const [stepError, setStepError] = useState<string | undefined>(undefined);

  const [folderError, setFolderError] = useState<string | undefined>(undefined);
  const [paneError, setPaneError] = useState<string | undefined>(undefined);

  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [keyCheckError, setKeyCheckError] = useState<string | undefined>(undefined);
  /** The Keychain check has run a while: macOS is probably showing its own access prompt. */
  const [keyCheckSlow, setKeyCheckSlow] = useState(false);
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyHasText, setKeyHasText] = useState(false);
  const [keyError, setKeyError] = useState<string | undefined>(undefined);
  const [keyTest, setKeyTest] = useState<KeyTest>(null);
  const keyInput = useRef<HTMLInputElement>(null);

  const headingRef = useRef<HTMLHeadingElement>(null);
  const keyChecked = useRef(false);
  const modelsStarted = useRef(false);
  const models = useModels();
  const {
    status: modelsStatus,
    downloading: modelsDownloading,
    download: downloadModels,
  } = models;
  const ready = modelsReady(models);

  useEffect(() => {
    headingRef.current?.focus();
  }, [step]);

  // Check the Keychain only once the privacy step is reached and Claude is selected, so opening
  // onboarding or choosing Local does not prompt for it.
  useEffect(() => {
    if (step < 2 || engine !== "Claude" || keyChecked.current) return;
    keyChecked.current = true;
    const slow = window.setTimeout(() => setKeyCheckSlow(true), 3000);
    commands
      .hasClaudeKey()
      .then((stored) => setHasKey((current) => (current === true ? true : stored)))
      .catch((e: unknown) => setKeyCheckError(describeError(e)))
      .finally(() => {
        window.clearTimeout(slow);
        setKeyCheckSlow(false);
      });
  }, [step, engine]);

  // Models download in the background once the privacy step is reached, even if the user moves on.
  useEffect(() => {
    if (step < 2 || modelsStarted.current || modelsStatus === null) return;
    modelsStarted.current = true;
    if (modelsStatus.turbo_present && modelsStatus.vad_present) return;
    if (!modelsDownloading) void downloadModels();
  }, [step, modelsStatus, modelsDownloading, downloadModels]);

  const navLocked = pending !== null || keyBusy;

  const saveStep = async (patch: Partial<Settings_Serialize>): Promise<boolean> => {
    setStepError(undefined);
    setPending("save");
    try {
      await save(patch);
      return true;
    } catch (e) {
      setStepError(describeError(e));
      return false;
    } finally {
      setPending(null);
    }
  };

  /** Everything chosen so far, so Skip keeps what the screens already showed (Rust's own defaults differ). */
  const choices = (): Partial<Settings_Serialize> => {
    const patch: Partial<Settings_Serialize> = {
      call_types: callTypes,
      user_name: name.trim(),
      language,
      summarizer: engine,
      onboarding_done: true,
    };
    if (folder !== initial.notes_folder) patch.notes_folder = folder;
    return patch;
  };

  const complete = async (kind: "skip" | "finish") => {
    setStepError(undefined);
    setPending(kind);
    try {
      await save(choices());
    } catch (e) {
      setStepError(describeError(e));
      setPending(null);
      return;
    }
    try {
      await commands.closeWindow("onboarding");
    } catch (e) {
      setStepError(describeError(e));
      setPending(null);
    }
  };

  const next = async () => {
    if (keyInput.current !== null && keyInput.current.value.trim() !== "") {
      setStepError("Save and test your key first, or clear the field.");
      return;
    }
    if (step === 0) {
      if (await saveStep({ call_types: callTypes })) setStep(1);
      return;
    }
    if (step === 1) {
      const patch: Partial<Settings_Serialize> = { user_name: name.trim(), language };
      if (folder !== initial.notes_folder) patch.notes_folder = folder;
      if (await saveStep(patch)) setStep(2);
      return;
    }
    if (step === 2) {
      if (await saveStep({ summarizer: engine })) setStep(3);
      return;
    }
    if (step === 3) {
      setStepError(undefined);
      setStep(4);
      return;
    }
    await complete("finish");
  };

  const back = () => {
    if (step === 0 || navLocked) return;
    setStepError(undefined);
    setStep((current) => Math.max(0, current - 1));
  };

  const changeFolder = async () => {
    setFolderError(undefined);
    try {
      const picked = await commands.pickFolder();
      if (picked !== null) setFolder(picked);
    } catch (e) {
      setFolderError(describeError(e));
    }
  };

  const openPane = (pane: PrivacyPane) => {
    setPaneError(undefined);
    commands.openPrivacyPane(pane).catch((e: unknown) => setPaneError(describeError(e)));
  };

  const saveClaudeKey = async () => {
    if (keyBusy) return;
    const input = keyInput.current;
    const key = input?.value.trim() ?? "";
    // The key lives only in the input's DOM value: it is cleared before the first await and
    // never enters React state or a log.
    if (input !== null) input.value = "";
    setKeyHasText(false);
    if (key === "") return;

    setKeyBusy(true);
    setKeyError(undefined);
    setKeyTest(null);
    try {
      await commands.setClaudeKey(key);
      setHasKey(true);
      try {
        await commands.testClaudeKey();
        setKeyTest("ok");
      } catch (e) {
        setKeyTest("failed");
        setKeyError(`Key saved, but the test failed: ${describeError(e)}`);
      }
    } catch (e) {
      setKeyError(describeError(e));
    } finally {
      setKeyBusy(false);
    }
  };

  const engineSummary =
    engine === "Ollama"
      ? "Local (Ollama)"
      : keyTest === "failed"
        ? "Claude, key not verified"
        : keyTest === "ok"
          ? "Claude, key saved and working"
          : hasKey === true
            ? "Claude, key saved"
            : "Claude, no key yet (add one in Settings)";

  return (
    <div className="onboarding">
      <header className="ob-head">
        <span className="ob-wordmark">Muninn</span>
        <button
          type="button"
          className="st-link"
          onClick={() => void complete("skip")}
          disabled={navLocked}
        >
          {pending === "skip" ? "Saving…" : "Skip setup"}
        </button>
      </header>

      <StepIndicator step={step} />

      <main className="ob-main">
        <section className="ob-step" aria-labelledby="ob-heading">
          <h1 id="ob-heading" ref={headingRef} tabIndex={-1} className="ob-h1">
            {STEP_TITLES[step] ?? "Setup"}
          </h1>

          {step === 0 && (
            <div className="ob-group" role="group" aria-labelledby="ob-role-label">
              <div className="ob-group__head">
                <span id="ob-role-label" className="ob-label">
                  Which calls do you take most?
                </span>
                <span className="st-badge">Optional</span>
              </div>
              <p className="ob-hint" role="status">
                {callTypes.length >= MAX_CALL_TYPES
                  ? `${callTypes.length} of ${MAX_CALL_TYPES} picked. Tap one to remove it.`
                  : `Pick up to ${MAX_CALL_TYPES}. It tunes your summaries, and you can change it later.`}
              </p>
              <div className="ob-roles">
                {CALL_TYPES.map((choice) => {
                  const on = callTypes.includes(choice.value);
                  return (
                    <button
                      key={choice.value}
                      type="button"
                      className={on ? "ob-role ob-role--on" : "ob-role"}
                      aria-pressed={on}
                      onClick={() =>
                        setCallTypes((current) =>
                          current.includes(choice.value)
                            ? current.filter((v) => v !== choice.value)
                            : current.length < MAX_CALL_TYPES
                              ? [...current, choice.value]
                              : current,
                        )
                      }
                    >
                      <span className="ob-role__title">{choice.title}</span>
                      <span className="ob-role__desc">{choice.description}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {step === 1 && (
            <div className="ob-form">
              <div className="ob-field">
                <label className="ob-label" htmlFor="ob-name">
                  Your name
                </label>
                <input
                  id="ob-name"
                  className="st-input"
                  type="text"
                  autoComplete="name"
                  placeholder="Your name"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
                <span className="ob-hint">Optional. Tells Huginn which lines are yours.</span>
              </div>

              <div className="ob-field" role="group" aria-labelledby="ob-language-label">
                <span id="ob-language-label" className="ob-label">
                  Notes language
                </span>
                <div className="st-seg">
                  {LANGUAGE_OPTIONS.map((option) => (
                    <button
                      key={option.value}
                      type="button"
                      className={
                        language === option.value ? "st-seg__btn st-seg__btn--on" : "st-seg__btn"
                      }
                      aria-pressed={language === option.value}
                      onClick={() => setLanguage(option.value)}
                    >
                      {option.text}
                    </button>
                  ))}
                </div>
                <span className="ob-hint">Auto detects the language on each note.</span>
              </div>

              <div className="ob-field">
                <span id="ob-folder-label" className="ob-label">
                  Notes folder
                </span>
                <div className="ob-folder">
                  <span id="ob-folder-path" className="ob-folder__path" title={folder}>
                    {folder}
                  </span>
                  <button
                    type="button"
                    className="st-btn"
                    aria-label="Change notes folder"
                    aria-describedby="ob-folder-path"
                    onClick={() => void changeFolder()}
                  >
                    Change…
                  </button>
                </div>
                <span className="ob-hint">New notes are written here.</span>
                {folderError !== undefined && (
                  <span className="ob-error" role="alert">
                    {folderError}
                  </span>
                )}
              </div>
            </div>
          )}

          {step === 2 && (
            <>
              <p className="ob-privacy">
                Audio never leaves this computer.
                <br />
                With Claude only the transcript text is sent, using your own key.
              </p>

              <fieldset className="ob-engines">
                <legend className="ob-label">Summary engine</legend>
                <div className="ob-engine-grid">
                  <label className={engine === "Claude" ? "ob-engine ob-engine--on" : "ob-engine"}>
                    <input
                      type="radio"
                      name="ob-engine"
                      value="Claude"
                      checked={engine === "Claude"}
                      disabled={keyBusy}
                      onChange={() => setEngine("Claude")}
                    />
                    <span className="ob-engine__text">
                      <span className="ob-engine__title">Claude</span>
                      <span className="ob-engine__desc">Best quality. Uses your own API key.</span>
                    </span>
                  </label>
                  <label className={engine === "Ollama" ? "ob-engine ob-engine--on" : "ob-engine"}>
                    <input
                      type="radio"
                      name="ob-engine"
                      value="Ollama"
                      checked={engine === "Ollama"}
                      disabled={keyBusy}
                      onChange={() => setEngine("Ollama")}
                    />
                    <span className="ob-engine__text">
                      <span className="ob-engine__title">Local (Ollama)</span>
                      <span className="ob-engine__desc">
                        Runs on this computer. Ollama must be installed.
                      </span>
                    </span>
                  </label>
                </div>
              </fieldset>

              {engine === "Claude" && (
                <div className="ob-key">
                  <label className="ob-label" htmlFor="ob-claude-key">
                    Claude API key
                  </label>
                  <div className="st-inline">
                    <input
                      id="ob-claude-key"
                      ref={keyInput}
                      className="st-input st-input--mono"
                      type="password"
                      autoComplete="off"
                      spellCheck={false}
                      placeholder="sk-ant-…"
                      disabled={keyBusy}
                      onChange={(e) => setKeyHasText(e.target.value.trim() !== "")}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && e.currentTarget.value.trim() !== "" && !keyBusy) {
                          e.preventDefault();
                          void saveClaudeKey();
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="st-btn"
                      onClick={() => void saveClaudeKey()}
                      disabled={!keyHasText || keyBusy}
                    >
                      {keyBusy ? "Testing…" : "Save and test"}
                    </button>
                  </div>
                  <span className="ob-hint">
                    {hasKey === true
                      ? "A key is already stored in the Keychain. Enter a new one to replace it."
                      : hasKey === false
                        ? "Not set. Stored in the Keychain once you save it."
                        : keyCheckError === undefined
                          ? keyCheckSlow
                            ? "Waiting for the Keychain. If macOS asks for access, answer it; Deny is fine, you can paste a key here instead."
                            : "Checking for a saved key…"
                          : "Could not read the Keychain. You can paste a key here, or add one later in Settings."}
                  </span>
                  {keyCheckError !== undefined && (
                    <span className="ob-error" role="alert">
                      {keyCheckError}
                    </span>
                  )}
                  {keyError !== undefined && (
                    <span className="ob-error" role="alert">
                      {keyError}
                    </span>
                  )}
                  {keyTest === "ok" && (
                    <span className="ob-success" role="status">
                      Key saved and tested.
                    </span>
                  )}
                </div>
              )}

              <div className="ob-model">
                <span className="ob-label">Speech models</span>
                {modelsStatus === null ? (
                  <>
                    <span className="ob-hint" role="status">
                      {models.error === null
                        ? "Checking speech models…"
                        : "Could not check the speech models."}
                    </span>
                    {models.error !== null && (
                      <span className="ob-error" role="alert">
                        {models.error}
                      </span>
                    )}
                  </>
                ) : ready ? (
                  <span className="ob-success" role="status">
                    Speech models are ready on this computer.
                  </span>
                ) : (
                  <ModelCard
                    models={models}
                    text="Muninn transcribes on this computer. Download the speech models to record your first call."
                  />
                )}
              </div>
            </>
          )}

          {step === 3 && (
            <>
              <div className="ob-perms">
                <PermissionRow
                  label="Microphone"
                  badge="Needed"
                  hint="Muninn records your voice. The first time you record, macOS asks for permission."
                  onOpen={() => openPane("Microphone")}
                />
                <PermissionRow
                  label="System Audio"
                  badge="Needed"
                  hint="Muninn records the other people on the call. After enabling Muninn, quit and open it again before the first call."
                  onOpen={() => openPane("SystemAudio")}
                />
                <PermissionRow
                  label="Calendar"
                  badge="Optional"
                  hint="Lets Muninn ask before a calendar meeting and brief you ten minutes ahead."
                  onOpen={() => openPane("Calendar")}
                />
              </div>
              {paneError !== undefined && (
                <p className="ob-error" role="alert">
                  {paneError}
                </p>
              )}
              <p className="ob-note">
                macOS asks for Microphone access at your first recording. For System Audio, turn on
                Muninn in the list, then relaunch Muninn.
              </p>
            </>
          )}

          {step === 4 && (
            <>
              <p className="ob-summary">
                Notes are saved to <span className="st-mono">{folder}</span>.
                <br />
                Language {LANGUAGE_TITLES[language]}; summaries use {engineSummary}.
              </p>
              {modelsStatus !== null && !ready && (
                <p className="ob-note">
                  {modelsDownloading
                    ? "Speech models are still downloading. Muninn keeps downloading them after you finish."
                    : "Speech models are not downloaded yet. You can download them from the menu bar app."}
                </p>
              )}
            </>
          )}
        </section>
      </main>

      <footer className="ob-foot">
        {stepError !== undefined && (
          <p className="ob-foot__error" role="alert">
            {stepError}
          </p>
        )}
        <div className="ob-foot__row">
          <button type="button" className="st-btn" onClick={back} disabled={step === 0 || navLocked}>
            Back
          </button>
          <button
            type="button"
            className="st-btn ob-btn--primary"
            onClick={() => void next()}
            disabled={navLocked}
          >
            {pending === "save" || pending === "finish" ? "Saving…" : step === 4 ? "Finish" : "Next"}
          </button>
        </div>
      </footer>
    </div>
  );
}
