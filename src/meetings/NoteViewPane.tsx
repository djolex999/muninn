import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  commands,
  events,
  type NoteView_Serialize,
  type Stage,
  type SuggestSection,
  type Suggestions_Serialize,
  type Template,
} from "../bindings";
import { REMINDERS_KEY, reminderNotice } from "../commitments/reminders";
import { describeError } from "../popover/useRecorder";
import { engineLabel, formatLongDate, languageName } from "../shared/dates";
import { hasTickedAction, RERUN_WARNING, SAFE_MARKDOWN_COMPONENTS } from "../notepad/NoteDoc";
import { macOr } from "../shared/platform";
import { NOTES_KEY } from "../shared/useNotes";
import { ProjectPicker } from "./ProjectPicker";
import { VoiceCard, VOICE_CARDS_KEY } from "./VoiceCard";
import { isFollowUp, splitSections } from "./sections";

const TRASH_NAME = macOr("Trash", "Recycle Bin");
const NOTE_KEY = "note";

const TEMPLATES: { value: Template; label: string }[] = [
  { value: "general", label: "General" },
  { value: "interview", label: "Interview" },
  { value: "one_on_one", label: "1:1" },
  { value: "deals", label: "Deals" },
  { value: "sales", label: "Sales" },
];

/** The note's template; a note without the key is General. */
function templateOf(note: NoteView_Serialize): Template {
  return TEMPLATES.find((t) => t.value === note.template)?.value ?? "general";
}

/** Huginn's suggestions for one note. Not part of the note until the user clicks Add. */
interface SuggestState {
  path: string;
  data: Suggestions_Serialize;
}

/** The PDF leads with the summary and leaves out decisions and actions (user's call, 2026-11-23). */
const PRINT_HIDDEN = new Set(["Odluke", "Akcije", "Decisions", "Actions"]);
/** Notes use Serbian or English headings and speaker labels (`labels: en` in the frontmatter); every reader takes both. */
const ACTIONS_HEADINGS = new Set(["Akcije", "Actions"]);
const QUESTIONS_HEADINGS = new Set(["Otvorena pitanja", "Open questions"]);
const ENGLISH_NOTE = /^## (Summary|Decisions|Actions|Open questions|Follow-up email)\s*$/m;
const PRINT_SUMMARY = new Set(["Sažetak", "Summary"]);

function sectionClass(heading: string | null, follow: boolean): string {
  const classes = ["mt-sec"];
  if (follow) classes.push("mt-sec--card");
  if (heading !== null && PRINT_HIDDEN.has(heading)) classes.push("mt-print-hide");
  if (heading !== null && PRINT_SUMMARY.has(heading)) classes.push("mt-sec--summary");
  return classes.join(" ");
}

/** The suggestion section a summary heading belongs to, if any. */
function sectionOf(heading: string | null): SuggestSection | null {
  if (heading !== null && ACTIONS_HEADINGS.has(heading)) return "Akcije";
  if (heading !== null && QUESTIONS_HEADINGS.has(heading)) return "OtvorenaPitanja";
  return isFollowUp(heading) ? "FollowUp" : null;
}

function withoutSuggestion(s: Suggestions_Serialize, section: SuggestSection, text: string): Suggestions_Serialize {
  switch (section) {
    case "Akcije":
      return { ...s, actions: s.actions.filter((t) => t !== text) };
    case "OtvorenaPitanja":
      return { ...s, questions: s.questions.filter((t) => t !== text) };
    case "FollowUp":
      return { ...s, followup: null };
  }
}

function suggestionTexts(s: Suggestions_Serialize, section: SuggestSection): string[] {
  switch (section) {
    case "Akcije":
      return s.actions;
    case "OtvorenaPitanja":
      return s.questions;
    case "FollowUp":
      return s.followup === null ? [] : [s.followup];
  }
}

function hasSuggestions(s: Suggestions_Serialize): boolean {
  return s.actions.length > 0 || s.questions.length > 0 || s.followup !== null;
}

function suggestionCount(s: Suggestions_Serialize): number {
  return s.actions.length + s.questions.length + (s.followup !== null ? 1 : 0);
}

/** Suggestion panels sit under their section, often below the fold: bring the first into view. */
function scrollToSuggestions(): void {
  // Two frames: the panels render after the state update that follows onSuccess.
  requestAnimationFrame(() =>
    requestAnimationFrame(() =>
      document.querySelector(".mt-suggest")?.scrollIntoView({ behavior: "smooth", block: "center" }),
    ),
  );
}

function SuggestionRow({
  path,
  section,
  text,
  onDone,
}: {
  path: string;
  section: SuggestSection;
  text: string;
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(text);
  const add = useMutation({
    mutationFn: () => commands.acceptSuggestion(path, section, value),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: [NOTE_KEY, path] });
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
      onDone();
    },
  });
  return (
    <li className="mt-suggest__row">
      {editing ? (
        section === "FollowUp" ? (
          <textarea
            className="mt-suggest__input"
            rows={6}
            value={value}
            aria-label="Edit suggestion"
            onChange={(e) => setValue(e.target.value)}
          />
        ) : (
          <input
            className="mt-suggest__input"
            type="text"
            value={value}
            aria-label="Edit suggestion"
            onChange={(e) => setValue(e.target.value)}
          />
        )
      ) : (
        <p className="mt-suggest__text">{text}</p>
      )}
      <div className="mt-suggest__buttons">
        <button
          className="mt-btn mt-btn--small mt-btn--primary"
          onClick={() => add.mutate()}
          disabled={add.isPending || value.trim() === ""}
        >
          Add
        </button>
        {!editing && (
          <button className="mt-btn mt-btn--small" onClick={() => setEditing(true)} disabled={add.isPending}>
            Edit
          </button>
        )}
        <button className="mt-btn mt-btn--small" onClick={onDone} disabled={add.isPending}>
          Skip
        </button>
      </div>
      {add.error && <p className="mt-error">{describeError(add.error)}</p>}
    </li>
  );
}

function SuggestionPanel({
  path,
  section,
  texts,
  onDone,
}: {
  path: string;
  section: SuggestSection;
  texts: string[];
  onDone: (section: SuggestSection, text: string) => void;
}) {
  return (
    <div className="mt-suggest">
      <h3 className="mt-suggest__title">Predlozi (nisu izgovoreni na sastanku)</h3>
      <ul className="mt-suggest__list">
        {texts.map((t) => (
          <SuggestionRow key={t} path={path} section={section} text={t} onDone={() => onDone(section, t)} />
        ))}
      </ul>
    </div>
  );
}

/** Observations Huginn makes but never writes into the note: read-only, no Add. */
function HintsBox({ hints, onDismiss }: { hints: string[]; onDismiss: () => void }) {
  return (
    <aside className="mt-hints" aria-label="Huginn noticed">
      <div className="mt-hints__head">
        <h3 className="mt-hints__title">Huginn noticed</h3>
        <button type="button" className="mt-btn mt-btn--small" onClick={onDismiss}>
          Dismiss
        </button>
      </div>
      <ul className="mt-hints__list">
        {hints.map((h) => (
          <li key={h}>{h}</li>
        ))}
      </ul>
    </aside>
  );
}

const OPEN_MINE = /^\s*[-*] \[ \] (?:Ja|Me):/gm;

/** "Add my actions to Reminders" for the Akcije section: one click, never automatic. */
function RemindersButton({ notePath, body }: { notePath: string; body: string }) {
  const client = useQueryClient();
  const [notice, setNotice] = useState<string | null>(null);
  const open = (body.match(OPEN_MINE) ?? []).length;
  const sent = useQuery({
    queryKey: [REMINDERS_KEY, [notePath]],
    queryFn: () => commands.remindersSent([notePath]),
    enabled: open > 0,
  });
  const add = useMutation({
    mutationFn: () => commands.addAllToReminders(notePath),
    onMutate: () => setNotice(null),
    onSuccess: async (report) => {
      setNotice(reminderNotice(report));
      await client.invalidateQueries({ queryKey: [REMINDERS_KEY] });
    },
    onError: (e) => setNotice(`Could not add to Reminders: ${describeError(e)}`),
  });
  if (open === 0) return null;
  const allSent = sent.data !== undefined && sent.data.length >= open;
  return (
    <div className="mt-sec__tools">
      {notice !== null && (
        <span className="mt-sec__note" role="status">
          {notice}
        </span>
      )}
      <button className="mt-btn mt-btn--small" onClick={() => add.mutate()} disabled={add.isPending || allSent}>
        {allSent ? "My actions are in Reminders" : "Add my actions to Reminders"}
      </button>
    </div>
  );
}

function Summary({
  notePath,
  markdown,
  suggest,
  onSuggestionDone,
}: {
  notePath: string;
  markdown: string;
  suggest: SuggestState | null;
  onSuggestionDone: (section: SuggestSection, text: string) => void;
}) {
  const [copied, setCopied] = useState(false);
  const copy = async (text: string) => {
    await navigator.clipboard.writeText(text);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };
  return (
    <>
      {splitSections(markdown).map((s, i) => {
        const follow = isFollowUp(s.heading);
        const section = sectionOf(s.heading);
        const texts = suggest !== null && section !== null ? suggestionTexts(suggest.data, section) : [];
        return (
          <section key={`${i}-${s.heading ?? ""}`} className={sectionClass(s.heading, follow)}>
            {s.heading !== null && (
              <div className="mt-sec__head">
                <h2 className="mt-sec__title">{s.heading}</h2>
                {follow && (
                  <button className="mt-btn mt-btn--small" onClick={() => void copy(s.body)}>
                    {copied ? "Copied" : "Copy"}
                  </button>
                )}
                {s.heading !== null && ACTIONS_HEADINGS.has(s.heading) && <RemindersButton notePath={notePath} body={s.body} />}
              </div>
            )}
            <div className="mt-md">
              <Markdown remarkPlugins={[remarkGfm]} components={SAFE_MARKDOWN_COMPONENTS}>{s.body}</Markdown>
            </div>
            {suggest !== null && section !== null && texts.length > 0 && (
              <SuggestionPanel path={suggest.path} section={section} texts={texts} onDone={onSuggestionDone} />
            )}
          </section>
        );
      })}
    </>
  );
}

/** One-mic notes label every line `Govornik`: the user names the people after the meeting. */
function PersonRow({ path, name }: { path: string; name: string }) {
  const client = useQueryClient();
  const [value, setValue] = useState(name);
  const rename = useMutation({
    mutationFn: () => commands.renameSpeaker(path, name, value.trim()),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: [NOTE_KEY, path] });
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
    },
  });
  const changed = value.trim() !== "" && value.trim() !== name;
  return (
    <li className="mt-people__row">
      <span className="mt-people__name">{name}</span>
      <input
        className="mt-people__input"
        type="text"
        value={value}
        maxLength={40}
        aria-label={`New name for ${name}`}
        onChange={(e) => setValue(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && changed && !rename.isPending) rename.mutate();
        }}
      />
      <button
        className="mt-btn mt-btn--small"
        onClick={() => rename.mutate()}
        disabled={!changed || rename.isPending}
      >
        Rename
      </button>
      {rename.error && <span className="mt-error">{describeError(rename.error)}</span>}
    </li>
  );
}

function People({ note }: { note: NoteView_Serialize }) {
  if (note.mode !== "in_person" || note.people.length === 0) return null;
  return (
    <section className="mt-people">
      <h2 className="mt-sec__title">People</h2>
      <ul className="mt-people__list">
        {note.people.map((p) => (
          // Keyed by name: after a rename the row is a new one with the new name.
          <PersonRow key={p} path={note.raw_path} name={p} />
        ))}
      </ul>
      <p className="mt-people__hint">
        One mic, so every line has the same label. Action owners (Ja = me, Oni = them) stay as they are.
      </p>
    </section>
  );
}

const VOICE_INFO_KEY = "voice-rename-info";

/** One separated voice (M26): a chip; click it to name the voice across the whole note. */
function VoiceChip({
  path,
  label,
  fingerprinted,
  suggestions,
  suggestedName,
  onOpenPerson,
}: {
  path: string;
  label: string;
  fingerprinted: boolean;
  suggestions: string[];
  /** M27: a remembered name this voice sounds like; nothing is renamed until it is clicked. */
  suggestedName?: string;
  onOpenPerson?: (name: string) => void;
}) {
  const client = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [remember, setRemember] = useState(true);
  const refresh = async () => {
    await client.invalidateQueries({ queryKey: [NOTE_KEY, path] });
    await client.invalidateQueries({ queryKey: [VOICE_INFO_KEY, path] });
    await client.invalidateQueries({ queryKey: [NOTES_KEY] });
  };
  const rename = useMutation({
    mutationFn: () => commands.renameVoice(path, label, value.trim(), fingerprinted && remember, false),
    onSuccess: async () => {
      setEditing(false);
      await refresh();
    },
  });
  const accept = useMutation({
    mutationFn: (name: string) => commands.renameVoice(path, label, name, true, false),
    onSuccess: refresh,
  });
  const dismiss = useMutation({
    mutationFn: () => commands.dismissVoiceSuggestion(path, label),
    onSuccess: refresh,
  });
  const listId = `voice-names-${label.replace(/\W+/g, "-")}`;
  if (!editing) {
    return (
      <li>
        <button
          type="button"
          className="mt-chip"
          title="Name this voice"
          onClick={() => {
            rename.reset();
            setValue("");
            setRemember(true);
            setEditing(true);
          }}
        >
          {label}
        </button>
        {suggestedName !== undefined && (
          <>
            <button
              type="button"
              className="mt-chip__suggest"
              title={`Name this voice ${suggestedName} and remember it`}
              disabled={accept.isPending || dismiss.isPending}
              onClick={() => accept.mutate(suggestedName)}
            >
              · {suggestedName}?
            </button>
            <button
              type="button"
              className="mt-chip__page"
              title="Not this person"
              aria-label={`Dismiss the suggestion ${suggestedName}`}
              disabled={accept.isPending || dismiss.isPending}
              onClick={() => dismiss.mutate()}
            >
              ×
            </button>
          </>
        )}
        {(accept.error ?? dismiss.error) && <span className="mt-error">{describeError(accept.error ?? dismiss.error)}</span>}
        {/* A named voice has a page; `Osoba N` is not a person yet. */}
        {onOpenPerson !== undefined && !/^(?:Osoba|Person) \d+$/.test(label) && (
          <button
            type="button"
            className="mt-chip__page"
            title={`Open ${label}'s page`}
            aria-label={`Open ${label}'s page`}
            onClick={() => onOpenPerson(label)}
          >
            ↗
          </button>
        )}
      </li>
    );
  }
  return (
    <li className="mt-chip-edit">
      <input
        className="mt-people__input"
        type="text"
        value={value}
        autoFocus
        maxLength={40}
        placeholder={label}
        list={listId}
        aria-label={`Name for ${label}`}
        disabled={rename.isPending}
        onChange={(e) => setValue(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && value.trim() !== "" && !rename.isPending) rename.mutate();
          if (e.key === "Escape") {
            rename.reset();
            setEditing(false);
          }
        }}
      />
      <datalist id={listId}>
        {suggestions.map((s) => (
          <option key={s} value={s} />
        ))}
      </datalist>
      {fingerprinted && (
        <label className="mt-chip-edit__remember">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          Remember this voice
        </label>
      )}
      {rename.error && <span className="mt-error">{describeError(rename.error)}</span>}
    </li>
  );
}

/** The other voices of a call, under the title. `Ja` (me) and `Oni` (everyone, unseparated) are not names. */
function VoicePeople({
  note,
  onOpenPerson,
}: {
  note: NoteView_Serialize;
  onOpenPerson?: (name: string) => void;
}) {
  const voices = note.people.filter((p) => !["Ja", "Oni", "Me", "Them"].includes(p));
  const shown = note.mode !== "in_person" && voices.length > 0;
  const info = useQuery({
    queryKey: [VOICE_INFO_KEY, note.raw_path],
    queryFn: () => commands.voiceRenameInfo(note.raw_path),
    enabled: shown,
  });
  if (!shown) return null;
  const fingerprinted = info.data?.fingerprinted ?? [];
  const suggestions = [...(info.data?.invited ?? []), ...(info.data?.remembered ?? [])].filter(
    (s, i, all) => all.indexOf(s) === i && !note.people.includes(s),
  );
  return (
    <ul className="mt-chips" aria-label="People">
      {voices.map((v) => (
        <VoiceChip
          key={v}
          path={note.raw_path}
          label={v}
          fingerprinted={fingerprinted.includes(v)}
          suggestions={suggestions}
          suggestedName={info.data?.suggested.find((s) => s.label === v)?.name}
          onOpenPerson={onOpenPerson}
        />
      ))}
    </ul>
  );
}

/** The title; click it to rename the note (Enter or leaving the field saves, Escape cancels). */
function NoteTitle({ note }: { note: NoteView_Serialize }) {
  const client = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(note.title);
  // Escape unmounts a focused input; the blur that follows must not save.
  const cancelled = useRef(false);
  const rename = useMutation({
    mutationFn: (title: string) => commands.renameNote(note.raw_path, title),
    onSuccess: async (newPath) => {
      setEditing(false);
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
      if (newPath === note.raw_path) {
        await client.invalidateQueries({ queryKey: [NOTE_KEY, note.raw_path] });
      } else {
        client.removeQueries({ queryKey: [NOTE_KEY, note.raw_path] });
        // Makes the Meetings window select the note under its new path.
        await commands.openMeetings(newPath);
      }
    },
  });
  const start = () => {
    cancelled.current = false;
    rename.reset();
    setValue(note.title);
    setEditing(true);
  };
  const save = () => {
    if (cancelled.current || rename.isPending) return;
    const title = value.trim();
    if (title === "" || title === note.title) {
      setEditing(false);
      return;
    }
    rename.mutate(title);
  };
  return (
    <>
      {editing ? (
        <input
          className="mt-note__title-input"
          type="text"
          value={value}
          autoFocus
          aria-label="Meeting title"
          disabled={rename.isPending}
          onChange={(e) => setValue(e.target.value)}
          onBlur={save}
          onKeyDown={(e) => {
            if (e.key === "Enter") save();
            if (e.key === "Escape") {
              cancelled.current = true;
              rename.reset();
              setEditing(false);
            }
          }}
        />
      ) : (
        <h1 className="mt-note__title">
          <button
            type="button"
            className="mt-note__title-btn"
            onClick={start}
            title={note.title_by_huginn ? "Named by Huginn. Click to rename." : "Rename"}
          >
            {note.title}
          </button>
        </h1>
      )}
      {rename.error && <p className="mt-error">{describeError(rename.error)}</p>}
    </>
  );
}

const REPROCESS_KEY = "reprocess-blocked";

/** The same note under another title: file names start with `YYYY-MM-DD HHMM`. */
function sameNote(a: string, b: string): boolean {
  const stamp = (path: string) => (path.split(/[\\/]/).pop() ?? "").slice(0, 15);
  return stamp(a) === stamp(b);
}

/** What the header shows while a reprocess job runs; null for a stage that ends it. */
function progressText(stage: Stage): string | null {
  switch (stage.stage) {
    case "AudioSaved":
      return "Starting…";
    case "Transcribing":
      return `Transcribing… ${stage.percent}%`;
    case "Summarizing":
      return "Summarizing…";
    case "WritingNote":
      return "Writing the note…";
    default:
      return null;
  }
}

/**
 * Reprocess state for one note: why it is disabled, the running job's progress, and a failure.
 * The pipeline events carry no note path, so while one reprocess runs the next job update is
 * taken to be its own (a recording that ends at the same moment can show up here for a second).
 */
function useReprocess(note: NoteView_Serialize) {
  const client = useQueryClient();
  const [progress, setProgress] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const blocked = useQuery({
    queryKey: [REPROCESS_KEY, note.raw_path],
    queryFn: () => commands.reprocessBlockedReason(note.raw_path),
  });
  const start = useMutation({
    mutationFn: () => commands.reprocessNote(note.raw_path),
    onMutate: () => {
      setFailure(null);
      setProgress("Starting…");
    },
    onError: () => setProgress(null),
  });
  const running = progress !== null;
  useEffect(() => {
    if (!running) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void events.pipelineUpdate
      .listen((e) => {
        const stage = e.payload.stage;
        const text = progressText(stage);
        if (text !== null) {
          setProgress(text);
          return;
        }
        setProgress(null);
        if (stage.stage === "Done") {
          // The new note has the old one's file name, unless it had no title and got one: reload
          // it, and the list. Followed only from the note that was reprocessed.
          if (stage.note_path !== note.raw_path && sameNote(stage.note_path, note.raw_path)) {
            void commands.openMeetings(stage.note_path);
          }
          void client.invalidateQueries({ queryKey: [NOTE_KEY] });
          void client.invalidateQueries({ queryKey: [NOTES_KEY] });
          void client.invalidateQueries({ queryKey: [REPROCESS_KEY] });
          // The voices can have other numbers now: nothing known about the old ones may show.
          void client.resetQueries({ queryKey: [VOICE_CARDS_KEY] });
          void client.resetQueries({ queryKey: [VOICE_INFO_KEY] });
        } else if (stage.stage === "Failed") {
          setFailure(stage.message);
        } else if (stage.stage === "Cancelled") {
          setFailure("Reprocess was cancelled. The note is unchanged.");
        } else if (stage.stage === "ModelMissing") {
          setFailure("The speech model is missing. Download it in Settings, then try again. The note is unchanged.");
        }
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [running, client, note.raw_path]);
  return { blocked: blocked.data ?? null, progress, failure, start, running };
}

function mmss(totalSeconds: number): string {
  const m = Math.floor(totalSeconds / 60);
  const s = totalSeconds % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

/** The note's own lines: on screen they live in Notes & Enhance, so this block only prints. */
function PrintNotes({ note }: { note: NoteView_Serialize }) {
  if (note.my_notes.length === 0) return null;
  return (
    <section className="mt-sec mt-print-only">
      <h2 className="mt-sec__title">My notes</h2>
      <ul className="mt-print-notes">
        {note.my_notes.map((l, i) => (
          <li key={i}>
            [{mmss(l.ts_s)}] {l.kind === "Moment" ? "{moment} " : l.tag !== null ? `{${l.tag.toLowerCase()}} ` : ""}
            {l.text}
          </li>
        ))}
      </ul>
    </section>
  );
}

function Header({
  note,
  onSuggest,
  onOpenPerson,
}: {
  note: NoteView_Serialize;
  onSuggest: (s: SuggestState) => void;
  onOpenPerson?: (name: string) => void;
}) {
  const client = useQueryClient();
  const reprocess = useReprocess(note);
  const [confirmingReprocess, setConfirmingReprocess] = useState(false);
  const exportPdf = useMutation({
    mutationFn: () => {
      // The print dialog suggests the window title as the PDF name; the command sets it.
      return commands.printNote(note.title);
    },
  });
  const suggestions = useMutation({
    mutationFn: () => commands.suggestForNote(note.raw_path),
    onSuccess: (data) => {
      onSuggest({ path: note.raw_path, data });
      if (hasSuggestions(data)) scrollToSuggestions();
    },
  });
  const draft = useMutation({ mutationFn: () => commands.draftSummaryMail(note.raw_path) });
  // `null` reruns with the note's own template; a value is the one picked in the select, which Rust
  // writes to the note together with the new summary.
  const rerun = useMutation({
    mutationFn: (template: Template | null) => commands.rerunSummary(note.raw_path, template),
    onSuccess: async ({ note_path }) => {
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
      if (note_path === note.raw_path) {
        await client.invalidateQueries({ queryKey: [NOTE_KEY, note.raw_path] });
      } else {
        // The note got a title, and a new file name with it.
        client.removeQueries({ queryKey: [NOTE_KEY, note.raw_path] });
        await commands.openMeetings(note_path);
      }
    },
  });
  const [confirming, setConfirming] = useState<{ template: Template | null } | null>(null);
  const startRerun = (template: Template | null) => {
    if (hasTickedAction(note.summary_md)) setConfirming({ template });
    else rerun.mutate(template);
  };
  const onRerun = () => startRerun(null);
  const confirmRerun = () => {
    const pending = confirming;
    setConfirming(null);
    if (pending !== null) rerun.mutate(pending.template);
  };
  // While the rerun runs (or waits for its confirm) the select shows the template being applied.
  const shownTemplate = confirming?.template ?? (rerun.isPending ? rerun.variables : null) ?? templateOf(note);
  const [confirmingTrash, setConfirmingTrash] = useState(false);
  const trash = useMutation({
    mutationFn: () => commands.trashNote(note.raw_path),
    onSuccess: async () => {
      setConfirmingTrash(false);
      client.removeQueries({ queryKey: [NOTE_KEY, note.raw_path] });
      // The list no longer has this note, so Meetings selects the newest one.
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
    },
  });
  const reveal = useMutation({ mutationFn: () => commands.revealInFinder(note.raw_path) });
  const obsidian = useMutation({ mutationFn: () => commands.openInObsidian(note.raw_path) });
  const engine = engineLabel(note.summary_engine);
  const parts = [
    formatLongDate(new Date(note.date_iso)),
    `${note.duration_min} min`,
    languageName(note.language),
    engine,
  ].filter((p): p is string => p !== null && p !== "");
  const error =
    rerun.error ??
    suggestions.error ??
    reveal.error ??
    obsidian.error ??
    draft.error ??
    trash.error ??
    reprocess.start.error ??
    exportPdf.error;

  return (
    <header className="mt-note__head">
      <div className="mt-note__titles">
        <NoteTitle note={note} />
        <VoicePeople note={note} onOpenPerson={onOpenPerson} />
        <div className="mt-note__meta">
          {parts.map((p, i) => (
            <span key={p}>
              {i > 0 && <span aria-hidden="true"> · </span>}
              {p}
            </span>
          ))}
          <span className="mt-project__sep" aria-hidden="true"> · </span>
          <ProjectPicker
            path={note.raw_path}
            project={note.project}
            onSaved={() => client.invalidateQueries({ queryKey: [NOTE_KEY, note.raw_path] })}
          />
        </div>
      </div>
      <div className="mt-note__actions">
        <button className="mt-btn" onClick={onRerun} disabled={rerun.isPending || confirming !== null}>
          {rerun.isPending ? (
            <>
              <span className="mt-spinner" aria-hidden="true" />
              Summarizing…
            </>
          ) : (
            "Rerun summary"
          )}
        </button>
        {note.mode !== "in_person" && (
          <label className="mt-hint mt-note__template">
            Template:
            <select
              className="mt-btn"
              value={shownTemplate}
              disabled={rerun.isPending || confirming !== null}
              onChange={(e) => startRerun(e.target.value as Template)}
              title="Huginn picks the kind of meeting from what was said. Picking one here reruns the summary and keeps your choice, also on Reprocess."
            >
              {TEMPLATES.map((t) => (
                <option key={t.value} value={t.value}>
                  {t.label}
                </option>
              ))}
            </select>
          </label>
        )}
        <button
          className="mt-btn"
          onClick={() => setConfirmingReprocess(true)}
          disabled={reprocess.blocked !== null || reprocess.running || confirmingReprocess || rerun.isPending}
          title={
            reprocess.blocked ??
            `Transcribes and summarizes the meeting again from the recording. The current note goes to the ${TRASH_NAME}.`
          }
        >
          {reprocess.running ? (
            <>
              <span className="mt-spinner" aria-hidden="true" />
              {reprocess.progress}
            </>
          ) : (
            "Reprocess"
          )}
        </button>
        <button
          className="mt-btn"
          onClick={() => exportPdf.mutate()}
          disabled={exportPdf.isPending}
          title="Opens the print dialog: choose Save as PDF."
        >
          Export PDF
        </button>
        <button
          className="mt-btn"
          onClick={() => suggestions.mutate()}
          disabled={suggestions.isPending}
          title="Huginn proposes actions, open questions and a follow-up (new items for filled sections too) and points out gaps. Nothing is written until you click Add."
        >
          {suggestions.isPending ? (
            <>
              <span className="mt-spinner" aria-hidden="true" />
              Thinking…
            </>
          ) : (
            "Huginn suggests"
          )}
        </button>
        <button
          className="mt-btn"
          onClick={() => draft.mutate()}
          disabled={draft.isPending}
          title="Opens a draft in your mail app. Nothing is sent."
        >
          Draft mail
        </button>
        <button
          className="mt-btn"
          onClick={() => void commands.openNotepad(note.raw_path)}
          title="Opens the note as a document: your own lines, Enhance notes and Show my notes only."
        >
          Notes &amp; Enhance
        </button>
        <button className="mt-btn" onClick={() => reveal.mutate()}>
          {macOr("Reveal in Finder", "Show in Explorer")}
        </button>
        <button className="mt-btn mt-btn--primary" onClick={() => obsidian.mutate()}>
          Open in Obsidian
        </button>
        <button
          className="mt-btn mt-btn--danger"
          onClick={() => setConfirmingTrash(true)}
          disabled={trash.isPending || confirmingTrash}
          title={macOr(
            "Moves the note to the Trash. Finder's Put Back restores it.",
            "Moves the note to the Recycle Bin. Restore it from the Recycle Bin.",
          )}
        >
          {macOr("Move to Trash", "Move to Recycle Bin")}
        </button>
      </div>
      {confirmingTrash && (
        <div className="mt-confirm" role="alertdialog" aria-label={`Move note to ${TRASH_NAME}?`}>
          <p>Move this note to the {TRASH_NAME}? Its audio in ~/Meetings/raw stays.</p>
          <button className="mt-btn mt-btn--danger" onClick={() => trash.mutate()} disabled={trash.isPending}>
            {macOr("Move to Trash", "Move to Recycle Bin")}
          </button>{" "}
          <button className="mt-btn" onClick={() => setConfirmingTrash(false)}>
            Cancel
          </button>
        </div>
      )}
      {reprocess.blocked !== null && <p className="mt-hint">Reprocess unavailable: {reprocess.blocked}.</p>}
      {confirmingReprocess && (
        <div className="mt-confirm" role="alertdialog" aria-label="Reprocess this meeting?">
          <p>
            Transcribe and summarize this meeting again from the recording? The current note goes to the {TRASH_NAME}; ticked
            actions are kept.
          </p>
          <button
            className="mt-btn mt-btn--primary"
            onClick={() => {
              setConfirmingReprocess(false);
              reprocess.start.mutate();
            }}
          >
            Reprocess
          </button>{" "}
          <button className="mt-btn" onClick={() => setConfirmingReprocess(false)}>
            Cancel
          </button>
        </div>
      )}
      {reprocess.failure !== null && <p className="mt-error">{reprocess.failure}</p>}
      {confirming && (
        <div className="mt-confirm" role="alertdialog" aria-label="Rerun summary?">
          <p>{RERUN_WARNING}</p>
          <button className="mt-btn mt-btn--primary" onClick={confirmRerun}>
            Rerun anyway
          </button>{" "}
          <button className="mt-btn" onClick={() => setConfirming(null)}>
            Cancel
          </button>
        </div>
      )}
      {suggestions.isSuccess && hasSuggestions(suggestions.data) && (
        <button type="button" className="mt-suggest__jump" onClick={scrollToSuggestions}>
          {suggestionCount(suggestions.data)} predlog(a) ispod ↓
        </button>
      )}
      {suggestions.isSuccess && !hasSuggestions(suggestions.data) && suggestions.data.hints.length === 0 && (
        <p className="mt-suggest__none">Nothing to suggest: nothing in the transcript to add or point out.</p>
      )}
      {error && <p className="mt-error">{describeError(error)}</p>}
    </header>
  );
}

export function NoteViewPane({
  path,
  onOpenPerson,
}: {
  path: string;
  onOpenPerson?: (name: string) => void;
}) {
  const client = useQueryClient();
  const note = useQuery({
    queryKey: [NOTE_KEY, path],
    queryFn: () => commands.getNote(path),
  });

  const [suggested, setSuggested] = useState<SuggestState | null>(null);

  if (note.isPending) return <p className="mt-empty">Loading…</p>;
  if (note.isError) return <p className="mt-error mt-empty">{describeError(note.error)}</p>;
  const n = note.data;
  // Suggestions belong to the note they were made for; another note shows none.
  const suggest = suggested !== null && suggested.path === n.raw_path ? suggested : null;
  const onSuggestionDone = (section: SuggestSection, text: string) =>
    setSuggested((s) => (s === null ? s : { ...s, data: withoutSuggestion(s.data, section, text) }));

  return (
    <main className="mt-note">
      <Header note={n} onSuggest={setSuggested} onOpenPerson={onOpenPerson} />
      <VoiceCard
        note={n}
        onChanged={async () => {
          await client.invalidateQueries({ queryKey: [NOTE_KEY, n.raw_path] });
          await client.invalidateQueries({ queryKey: [VOICE_INFO_KEY, n.raw_path] });
          await client.invalidateQueries({ queryKey: [NOTES_KEY] });
        }}
      />
      <div className="mt-note__body" lang={n.language === "en" ? "en" : "sr"}>
        {suggest !== null && suggest.data.hints.length > 0 && (
          <HintsBox
            hints={suggest.data.hints}
            onDismiss={() => setSuggested((s) => (s === null ? s : { ...s, data: { ...s.data, hints: [] } }))}
          />
        )}
        <Summary notePath={n.raw_path} markdown={n.summary_md} suggest={suggest} onSuggestionDone={onSuggestionDone} />
        <PrintNotes note={n} />
        <People note={n} />
        <details className="mt-transcript">
          <summary>{ENGLISH_NOTE.test(n.summary_md) ? "Transcript" : "Transkript"} · {n.duration_min} min</summary>
          <div className="mt-transcript__lines">
            {n.transcript.map((l, i) => (
              <p key={i} className="mt-transcript__line">
                {l.ts !== "" && <span className="mt-transcript__ts">[{l.ts}]</span>}{" "}
                {l.speaker !== "" && <strong>{l.speaker}:</strong>} {l.text}
              </p>
            ))}
          </div>
        </details>
      </div>
    </main>
  );
}
