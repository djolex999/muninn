import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";
import {
  commands,
  type Language,
  type PrivacyPane,
  type Settings_Serialize,
  type Summarizer,
} from "../bindings";
import { describeError } from "../popover/useRecorder";
import { useModels } from "../popover/useModels";
import { useSettings } from "../shared/useSettings";
import { ROLES } from "./roles";
import "./onboarding.css";

type SaveSettings = (patch: Partial<Settings_Serialize>) => Promise<Settings_Serialize>;
type Pending = "save" | "skip" | "finish" | null;

const STEP_LABELS = ["Welcome", "You", "Privacy", "Access", "Done"] as const;
const STEP_TITLES = [
  "Welcome to Muninn",
  "A little about you",
  "Privacy and engine",
  "Let Muninn listen",
  "You're set.",
] as const;
const STEP_LEADS = [
  "Muninn records the call, keeps the transcript on this computer, and turns it into a note you can search.",
  "These details go into your notes and help Huginn know whose voice is yours.",
  "Choose how Muninn turns a transcript into a note.",
  "Muninn needs two permissions to record both sides of a call. You can change them later in Settings.",
  "Here is what Muninn will use. You can change all of it later in Settings.",
] as const;
const DEFAULT_NOTES_FOLDER = "~/Documents/Muninn";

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

function preferredLanguage(): Language {
  const language = navigator.language.toLowerCase();
  return language.startsWith("sr") || language.startsWith("hr") || language.startsWith("bs") ? "Sr" : "En";
}

function roleTitle(value: string): string {
  return ROLES.find((role) => role.value === value)?.title ?? "Not chosen";
}

function megabytes(bytes: number): string {
  return Math.round(bytes / 1_000_000).toString();
}

function StepIndicator({ step }: { step: number }) {
  return (
    <nav className="ob-progress" aria-label="Setup steps">
      <ol className="ob-progress__list">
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
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

function PermissionRow(props: {
  label: string;
  hint: string;
  badge: string;
  busy: boolean;
  disabled: boolean;
  onOpen: () => void;
}) {
  return (
    <div className="ob-perm">
      <div className="ob-perm__text">
        <div className="ob-perm__head">
          <span className="ob-perm__label">{props.label}</span>
          <span className="ob-badge">{props.badge}</span>
        </div>
        <span className="ob-hint">{props.hint}</span>
      </div>
      <button
        type="button"
        className="ob-btn"
        aria-label={`Open ${props.label} settings`}
        onClick={props.onOpen}
        disabled={props.disabled}
      >
        {props.busy ? "Opening…" : "Open settings"}
      </button>
    </div>
  );
}

function SummaryRow({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="ob-summary__row">
      <dt>{label}</dt>
      <dd className={mono === true ? "ob-mono" : undefined}>{value}</dd>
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
  const [role, setRole] = useState(initial.role);
  const [name, setName] = useState(initial.user_name);
  const [language, setLanguage] = useState<Language>(preferredLanguage);
  const [folder, setFolder] = useState(DEFAULT_NOTES_FOLDER);
  const [engine, setEngine] = useState<Summarizer>(initial.summarizer);
  const [pending, setPending] = useState<Pending>(null);
  const [stepError, setStepError] = useState<string | undefined>(undefined);

  const [folderBusy, setFolderBusy] = useState(false);
  const [folderError, setFolderError] = useState<string | undefined>(undefined);

  const [paneBusy, setPaneBusy] = useState<PrivacyPane | null>(null);
  const [paneError, setPaneError] = useState<string | undefined>(undefined);

  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [keyCheckError, setKeyCheckError] = useState<string | undefined>(undefined);
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyHasText, setKeyHasText] = useState(false);
  const [keyError, setKeyError] = useState<string | undefined>(undefined);
  const [keyOk, setKeyOk] = useState<string | undefined>(undefined);
  const keyInput = useRef<HTMLInputElement>(null);

  const headingRef = useRef<HTMLHeadingElement>(null);
  const keyChecked = useRef(false);
  const modelsStarted = useRef(false);
  const models = useModels();
  const {
    status: modelsStatus,
    downloading: modelsDownloading,
    fraction,
    downloadedBytes,
    totalBytes,
    error: modelsError,
    download: downloadModels,
  } = models;

  useEffect(() => {
    headingRef.current?.focus();
  }, [step]);

  // Check the Keychain only once the privacy step is reached and Claude is selected, so opening
  // onboarding or choosing Local does not prompt for it.
  useEffect(() => {
    if (step < 2 || engine !== "Claude" || keyChecked.current) return;
    keyChecked.current = true;
    commands
      .hasClaudeKey()
      .then((stored) => setHasKey((current) => (current === true ? true : stored)))
      .catch((e: unknown) => setKeyCheckError(describeError(e)));
  }, [step, engine]);

  // Models download in the background once the privacy step is reached, even if the user moves on.
  useEffect(() => {
    if (step < 2 || modelsStarted.current || modelsStatus === null) return;
    modelsStarted.current = true;
    if (modelsStatus.turbo_present && modelsStatus.vad_present) return;
    if (!modelsStatus.downloading) void downloadModels();
  }, [step, modelsStatus, downloadModels]);

  const navLocked = pending !== null || keyBusy || folderBusy;
  const modelsReady =
    modelsStatus !== null && modelsStatus.turbo_present && modelsStatus.vad_present;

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

  const complete = async (kind: "skip" | "finish") => {
    setStepError(undefined);
    setPending(kind);
    try {
      await save({ onboarding_done: true });
    } catch (e) {
      setStepError(describeError(e));
      setPending(null);
      return;
    }
    try {
      await getCurrentWindow().close();
    } catch (e) {
      setStepError(describeError(e));
      setPending(null);
    }
  };

  const next = async () => {
    if (step === 0) {
      if (await saveStep({ role })) setStep(1);
      return;
    }
    if (step === 1) {
      if (await saveStep({ user_name: name.trim(), language, notes_folder: folder })) setStep(2);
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
    setFolderBusy(true);
    try {
      const picked = await commands.pickFolder();
      if (picked !== null) setFolder(picked);
    } catch (e) {
      setFolderError(describeError(e));
    } finally {
      setFolderBusy(false);
    }
  };

  const openPane = async (pane: PrivacyPane) => {
    setPaneError(undefined);
    setPaneBusy(pane);
    try {
      await commands.openPrivacyPane(pane);
    } catch (e) {
      setPaneError(describeError(e));
    } finally {
      setPaneBusy(null);
    }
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
    setKeyOk(undefined);
    try {
      await commands.setClaudeKey(key);
      setHasKey(true);
      setEngine("Claude");
      try {
        await commands.testClaudeKey();
        setKeyOk("Key saved and tested.");
      } catch (e) {
        setKeyError(`Key saved, but the test failed: ${describeError(e)}`);
      }
    } catch (e) {
      setKeyError(describeError(e));
    } finally {
      setKeyBusy(false);
    }
  };

  const primaryLabel = step === 4 ? "Finish" : "Next";
  const engineSummary =
    engine === "Ollama"
      ? "Local (Ollama)"
      : hasKey === true
        ? "Claude, key saved"
        : hasKey === false
          ? "Claude, key not added yet"
          : "Claude";

  return (
    <div className="onboarding">
      <header className="ob-head">
        <span className="ob-wordmark">Muninn</span>
        <button
          type="button"
          className="ob-link"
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
          <p className="ob-lead">{STEP_LEADS[step] ?? ""}</p>

          {step === 0 && (
            <div className="ob-group" role="group" aria-labelledby="ob-role-label">
              <div className="ob-group__head">
                <span id="ob-role-label" className="ob-label">
                  What do you do?
                </span>
                <span className="ob-badge">Optional</span>
              </div>
              <p className="ob-hint">It helps Huginn choose what to look for. You can change it later.</p>
              <div className="ob-roles">
                {ROLES.map((choice) => (
                  <button
                    key={choice.value}
                    type="button"
                    className={role === choice.value ? "ob-role ob-role--on" : "ob-role"}
                    aria-pressed={role === choice.value}
                    onClick={() => setRole((current) => (current === choice.value ? "" : choice.value))}
                  >
                    <span className="ob-role__title">{choice.title}</span>
                    <span className="ob-role__desc">{choice.description}</span>
                  </button>
                ))}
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
                  className="ob-input"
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
                <div className="ob-seg">
                  {LANGUAGE_OPTIONS.map((option) => (
                    <button
                      key={option.value}
                      type="button"
                      className={
                        language === option.value ? "ob-seg__btn ob-seg__btn--on" : "ob-seg__btn"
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
                <span className="ob-label">Notes folder</span>
                <div className="ob-folder">
                  <span className="ob-folder__path" title={folder}>
                    {folder}
                  </span>
                  <button
                    type="button"
                    className="ob-btn"
                    onClick={() => void changeFolder()}
                    disabled={folderBusy}
                  >
                    {folderBusy ? "Choosing…" : "Change…"}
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
                  <div className="ob-inline">
                    <input
                      id="ob-claude-key"
                      ref={keyInput}
                      className="ob-input ob-input--mono"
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
                      className="ob-btn"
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
                          ? "Checking for a saved key…"
                          : "Could not check for a saved key."}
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
                  {keyOk !== undefined && (
                    <span className="ob-success" role="status">
                      {keyOk}
                    </span>
                  )}
                </div>
              )}

              <div className="ob-model">
                <span className="ob-label">Speech models</span>
                {modelsStatus === null ? (
                  <>
                    <span className="ob-hint" role="status">
                      {modelsError === null ? "Checking speech models…" : "Could not check the speech models."}
                    </span>
                    {modelsError !== null && (
                      <span className="ob-error" role="alert">
                        {modelsError}
                      </span>
                    )}
                  </>
                ) : modelsReady ? (
                  <span className="ob-success" role="status">
                    Speech models are ready on this computer.
                  </span>
                ) : (
                  <>
                    {modelsDownloading ? (
                      <>
                        <div
                          className="ob-model__bar"
                          role="progressbar"
                          aria-label="Speech model download progress"
                          aria-valuemin={0}
                          aria-valuemax={100}
                          aria-valuenow={Math.round(fraction * 100)}
                        >
                          <div
                            className="ob-model__fill"
                            style={{ width: `${(fraction * 100).toFixed(1)}%` }}
                          />
                        </div>
                        <div className="ob-model__meta">
                          <span>
                            {totalBytes > 0
                              ? `${megabytes(downloadedBytes)} of ${megabytes(totalBytes)} MB`
                              : "Starting…"}
                          </span>
                        </div>
                      </>
                    ) : (
                      <div className="ob-model__meta">
                        <span>Not downloaded yet.</span>
                        <button
                          type="button"
                          className="ob-link"
                          onClick={() => void downloadModels()}
                        >
                          Download now
                        </button>
                      </div>
                    )}
                    {modelsError !== null && (
                      <span className="ob-error" role="alert">
                        {modelsError}
                      </span>
                    )}
                  </>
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
                  busy={paneBusy === "Microphone"}
                  disabled={paneBusy !== null}
                  onOpen={() => void openPane("Microphone")}
                />
                <PermissionRow
                  label="System Audio"
                  badge="Needed"
                  hint="Muninn records the other people on the call. After enabling Muninn, quit and open it again before the first call."
                  busy={paneBusy === "SystemAudio"}
                  disabled={paneBusy !== null}
                  onOpen={() => void openPane("SystemAudio")}
                />
                <PermissionRow
                  label="Calendar"
                  badge="Optional"
                  hint="Lets Muninn ask before a calendar meeting and brief you ten minutes ahead."
                  busy={paneBusy === "Calendar"}
                  disabled={paneBusy !== null}
                  onOpen={() => void openPane("Calendar")}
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
              <dl className="ob-summary">
                <SummaryRow label="Role" value={roleTitle(role)} />
                <SummaryRow label="Your name" value={name.trim() === "" ? "Not set" : name.trim()} />
                <SummaryRow label="Language" value={LANGUAGE_TITLES[language]} />
                <SummaryRow label="Notes folder" value={folder} mono />
                <SummaryRow label="Summary engine" value={engineSummary} />
              </dl>
              {modelsStatus !== null && !modelsReady && (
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
          <button
            type="button"
            className="ob-btn"
            onClick={back}
            disabled={step === 0 || navLocked}
          >
            Back
          </button>
          <span className="ob-foot__count">
            Step {step + 1} of {STEP_LABELS.length}
          </span>
          <button
            type="button"
            className="ob-btn ob-btn--primary"
            onClick={() => void next()}
            disabled={navLocked}
          >
            {pending === "save" || pending === "finish" ? "Saving…" : primaryLabel}
          </button>
        </div>
      </footer>
    </div>
  );
}
