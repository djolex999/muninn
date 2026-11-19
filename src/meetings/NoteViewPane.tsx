import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { commands, type NoteView_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { engineLabel, formatLongDate, languageName } from "../shared/dates";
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
              <Markdown remarkPlugins={[remarkGfm]}>{s.body}</Markdown>
            </div>
          </section>
        );
      })}
    </>
  );
}

function Header({ note }: { note: NoteView_Serialize }) {
  const client = useQueryClient();
  const rerun = useMutation({
    mutationFn: () => commands.rerunSummary(note.raw_path),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: [NOTE_KEY, note.raw_path] });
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
  const error = rerun.error ?? reveal.error ?? obsidian.error;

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
        <button className="mt-btn" onClick={() => rerun.mutate()} disabled={rerun.isPending}>
          {rerun.isPending ? (
            <>
              <span className="mt-spinner" aria-hidden="true" />
              Summarizing…
            </>
          ) : (
            "Rerun summary"
          )}
        </button>
        <button className="mt-btn" onClick={() => reveal.mutate()}>
          Reveal in Finder
        </button>
        <button className="mt-btn mt-btn--primary" onClick={() => obsidian.mutate()}>
          Open in Obsidian
        </button>
      </div>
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
