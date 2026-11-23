import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { commands, type NoteView_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { engineLabel, formatLongDate, languageName } from "../shared/dates";
import { hasTickedAction, RERUN_WARNING, SAFE_MARKDOWN_COMPONENTS } from "../notepad/NoteDoc";
import { NOTES_KEY } from "../shared/useNotes";
import { isFollowUp, splitSections } from "./sections";

const NOTE_KEY = "note";

function Summary({ markdown }: { markdown: string }) {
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
        return (
          <section key={`${i}-${s.heading ?? ""}`} className={follow ? "mt-sec mt-sec--card" : "mt-sec"}>
            {s.heading !== null && (
              <div className="mt-sec__head">
                <h2 className="mt-sec__title">{s.heading}</h2>
                {follow && (
                  <button className="mt-btn mt-btn--small" onClick={() => void copy(s.body)}>
                    {copied ? "Copied" : "Copy"}
                  </button>
                )}
              </div>
            )}
            <div className="mt-md">
              <Markdown remarkPlugins={[remarkGfm]} components={SAFE_MARKDOWN_COMPONENTS}>{s.body}</Markdown>
            </div>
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
        One mic, so every line has the same label. Action owners (Ja, Oni) stay as they are.
      </p>
    </section>
  );
}

function Header({ note }: { note: NoteView_Serialize }) {
  const client = useQueryClient();
  const draft = useMutation({ mutationFn: () => commands.draftSummaryMail(note.raw_path) });
  const rerun = useMutation({
    mutationFn: () => commands.rerunSummary(note.raw_path),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: [NOTE_KEY, note.raw_path] });
      await client.invalidateQueries({ queryKey: [NOTES_KEY] });
    },
  });
  const [confirming, setConfirming] = useState(false);
  const onRerun = () => {
    if (hasTickedAction(note.summary_md)) setConfirming(true);
    else rerun.mutate();
  };
  const confirmRerun = () => {
    setConfirming(false);
    rerun.mutate();
  };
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
  const error = rerun.error ?? reveal.error ?? obsidian.error ?? draft.error ?? trash.error;

  return (
    <header className="mt-note__head">
      <div className="mt-note__titles">
        <h1 className="mt-note__title">{note.title}</h1>
        <div className="mt-note__meta">
          {parts.map((p, i) => (
            <span key={p}>
              {i > 0 && <span aria-hidden="true"> · </span>}
              {p}
            </span>
          ))}
        </div>
      </div>
      <div className="mt-note__actions">
        <button className="mt-btn" onClick={onRerun} disabled={rerun.isPending || confirming}>
          {rerun.isPending ? (
            <>
              <span className="mt-spinner" aria-hidden="true" />
              Summarizing…
            </>
          ) : (
            "Rerun summary"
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
          Reveal in Finder
        </button>
        <button className="mt-btn mt-btn--primary" onClick={() => obsidian.mutate()}>
          Open in Obsidian
        </button>
        <button
          className="mt-btn mt-btn--danger"
          onClick={() => setConfirmingTrash(true)}
          disabled={trash.isPending || confirmingTrash}
          title="Moves the note to the Trash. Finder's Put Back restores it."
        >
          Move to Trash
        </button>
      </div>
      {confirmingTrash && (
        <div className="mt-confirm" role="alertdialog" aria-label="Move note to Trash?">
          <p>Move this note to the Trash? Its audio in ~/Meetings/raw stays.</p>
          <button className="mt-btn mt-btn--danger" onClick={() => trash.mutate()} disabled={trash.isPending}>
            Move to Trash
          </button>{" "}
          <button className="mt-btn" onClick={() => setConfirmingTrash(false)}>
            Cancel
          </button>
        </div>
      )}
      {confirming && (
        <div className="mt-confirm" role="alertdialog" aria-label="Rerun summary?">
          <p>{RERUN_WARNING}</p>
          <button className="mt-btn mt-btn--primary" onClick={confirmRerun}>
            Rerun anyway
          </button>{" "}
          <button className="mt-btn" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      )}
      {error && <p className="mt-error">{describeError(error)}</p>}
    </header>
  );
}

export function NoteViewPane({ path }: { path: string }) {
  const note = useQuery({
    queryKey: [NOTE_KEY, path],
    queryFn: () => commands.getNote(path),
  });

  if (note.isPending) return <p className="mt-empty">Loading…</p>;
  if (note.isError) return <p className="mt-error mt-empty">{describeError(note.error)}</p>;
  const n = note.data;

  return (
    <main className="mt-note">
      <Header note={n} />
      <div className="mt-note__body" lang={n.language === "en" ? "en" : "sr"}>
        <Summary markdown={n.summary_md} />
        <People note={n} />
        <details className="mt-transcript">
          <summary>Transkript · {n.duration_min} min</summary>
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
