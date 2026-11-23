import { useMutation } from "@tanstack/react-query";
import { useRef, useState } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { commands, type Answer } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatLongDate } from "../shared/dates";
import { useIndexRefresh } from "../shared/useIndex";

const MAX_RECENT = 5;

/** The last questions of this run. Module state, so they survive switching to another section. */
let recentQuestions: string[] = [];

function remember(question: string): string[] {
  recentQuestions = [question, ...recentQuestions.filter((q) => q !== question)].slice(0, MAX_RECENT);
  return recentQuestions;
}

/** `[2]` becomes a link to `#cite-2`; the renderer below turns those links into buttons. */
function linkCitations(markdown: string): string {
  return markdown.replace(/\[(\d+)\]/g, "[$1](#cite-$1)");
}

const CITE_HREF = /^#cite-(\d+)$/;

function dateLabel(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : formatLongDate(d);
}

interface Asked {
  question: string;
  answer: Answer;
}

export function AskPane({ onOpenNote }: { onOpenNote: (path: string) => void }) {
  const indexError = useIndexRefresh();
  const [text, setText] = useState("");
  const [recent, setRecent] = useState<string[]>(recentQuestions);
  const [asked, setAsked] = useState<Asked | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  const ask = useMutation({
    mutationFn: (question: string) => commands.askMuninn(question),
    onSuccess: (answer, question) => setAsked({ question, answer }),
  });

  const submit = (question: string) => {
    const q = question.trim();
    if (q === "" || ask.isPending) return;
    setText(q);
    setRecent(remember(q));
    setAsked(null);
    ask.mutate(q);
  };

  // Links in the answer: `[k]` opens citation k; any other link is plain text (model output must
  // not navigate the webview).
  const components: Components = {
    img: () => null,
    a: ({ href, children }) => {
      const k = CITE_HREF.exec(href ?? "")?.[1];
      const citation = k === undefined ? undefined : asked?.answer.citations[Number(k) - 1];
      if (citation === undefined) return <span>{children}</span>;
      return (
        <button
          type="button"
          className="mt-cite"
          title={citation.title}
          onClick={() => onOpenNote(citation.path)}
        >
          {children}
        </button>
      );
    },
  };

  return (
    <main className="mt-ask">
      <header className="mt-ask__head">
        <h1 className="mt-ask__title">Ask</h1>
        <p className="mt-ask__sub">
          Ask about all your notes. The answer uses only the notes it cites.
        </p>
      </header>

      <form
        className="mt-ask__form"
        onSubmit={(e) => {
          e.preventDefault();
          submit(text);
        }}
      >
        <label className="mt-visually-hidden" htmlFor="mt-ask-input">
          Your question
        </label>
        <textarea
          id="mt-ask-input"
          ref={inputRef}
          className="mt-ask__input"
          rows={2}
          placeholder="What did I promise Nevena? Which prices did we mention in October?"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            // Enter asks; Shift+Enter is a new line. Not while an IME is composing.
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              submit(text);
            }
          }}
        />
        <button type="submit" className="mt-btn mt-btn--primary" disabled={ask.isPending || text.trim() === ""}>
          {ask.isPending ? "Asking…" : "Ask"}
        </button>
      </form>

      {recent.length > 0 && (
        <div className="mt-ask__recent" aria-label="Recent questions">
          {recent.map((q) => (
            <button key={q} type="button" className="mt-ask__chip" disabled={ask.isPending} onClick={() => submit(q)}>
              {q}
            </button>
          ))}
        </div>
      )}

      {indexError !== null && <p className="mt-error">Could not read the notes folder: {indexError}</p>}
      {ask.isPending && <p className="mt-hint">Reading your notes…</p>}
      {ask.isError && <p className="mt-error">{describeError(ask.error)}</p>}

      {asked !== null && (
        <section className="mt-ask__answer" aria-live="polite">
          <div className="mt-md">
            <Markdown remarkPlugins={[remarkGfm]} components={components}>
              {linkCitations(asked.answer.text_md)}
            </Markdown>
          </div>
          {asked.answer.citations.length > 0 && (
            <div className="mt-ask__sources">
              <h2 className="mt-ask__sources-title">Sources</h2>
              <ol className="mt-ask__list">
                {asked.answer.citations.map((c, i) => (
                  <li key={c.path}>
                    <button type="button" className="mt-ask__source" onClick={() => onOpenNote(c.path)}>
                      <span className="mt-ask__num">{i + 1}</span>
                      <span className="mt-ask__source-title">{c.title}</span>
                      <span className="mt-ask__source-date">{dateLabel(c.date)}</span>
                    </button>
                  </li>
                ))}
              </ol>
            </div>
          )}
        </section>
      )}
    </main>
  );
}
