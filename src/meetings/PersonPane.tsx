import { useQuery } from "@tanstack/react-query";
import { commands, type Commitment_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { formatLongDate } from "../shared/dates";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";

function dateLabel(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : formatLongDate(d);
}

const rowKey = (c: Commitment_Serialize) => `${c.note_path}:${c.line_no}`;

function meetingsLabel(n: number): string {
  return n === 1 ? "1 meeting" : `${n} meetings`;
}

/** Everyone who was in a meeting, and the page of the one chosen. */
export function PeopleSection({
  selected,
  onSelect,
  onOpenNote,
}: {
  selected: string | null;
  onSelect: (name: string) => void;
  onOpenNote: (path: string) => void;
}) {
  const indexError = useIndexRefresh();
  const people = useQuery({
    queryKey: [INDEX_KEY, "people"],
    queryFn: () => commands.peopleList(),
  });
  const list = people.data ?? [];
  // Nothing chosen yet: the person met most recently.
  const shown = selected ?? list[0]?.name ?? null;
  // `Nevena` from a chip and `nevena` in the list are one person (the index folds case).
  const isShown = (name: string) => shown !== null && name.toLowerCase() === shown.toLowerCase();

  return (
    <>
      <aside className="mt-side">
        <div className="mt-side__top">
          <span className="mt-side__title">People</span>
        </div>
        <nav className="mt-list" aria-label="People">
          {indexError !== null && <p className="mt-error">Could not read the notes folder: {indexError}</p>}
          {people.isError && <p className="mt-error">{describeError(people.error)}</p>}
          {people.isPending && <p className="mt-hint">Reading your notes…</p>}
          {people.isSuccess && list.length === 0 && (
            <p className="mt-hint">
              Nobody yet. Names come from a note's people list and the invited names of a call.
            </p>
          )}
          {list.map((p) => (
            <button
              key={p.name}
              className={isShown(p.name) ? "mt-item mt-item--active" : "mt-item"}
              aria-current={isShown(p.name) ? "page" : undefined}
              onClick={() => onSelect(p.name)}
            >
              <span className="mt-item__title">{p.name}</span>
              <span className="mt-item__sub">
                {meetingsLabel(p.meetings)} · {dateLabel(p.last_date)}
              </span>
            </button>
          ))}
        </nav>
      </aside>
      {shown !== null ? (
        <PersonPane key={shown} name={shown} onOpenNote={onOpenNote} />
      ) : (
        <main className="mt-brief" />
      )}
    </>
  );
}

function PersonPane({ name, onOpenNote }: { name: string; onOpenNote: (path: string) => void }) {
  const person = useQuery({
    queryKey: [INDEX_KEY, "person", name],
    queryFn: () => commands.person(name),
  });
  const data = person.data;

  return (
    <main className="mt-brief">
      <header className="mt-brief__head">
        <h1 className="mt-brief__title">{data ? data.name : name}</h1>
        {data && <p className="mt-brief__sub">{meetingsLabel(data.meetings.length)}</p>}
      </header>

      {person.isPending && <p className="mt-hint">Reading your notes…</p>}
      {person.isError && <p className="mt-error">{describeError(person.error)}</p>}

      {data && data.meetings.length === 0 && (
        <p className="mt-hint">No meeting with this name in your notes yet.</p>
      )}

      {data && data.meetings.length > 0 && (
        <section className="mt-brief__section">
          <h2 className="mt-brief__h">Meetings</h2>
          <ul className="mt-brief__list">
            {data.meetings.map((m) => (
              <li key={m.path}>
                <button type="button" className="mt-brief__note" onClick={() => onOpenNote(m.path)}>
                  <span className="mt-brief__note-title">{m.title}</span>
                  <span className="mt-brief__note-date">{dateLabel(m.date_iso)}</span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {data && data.their_actions.length > 0 && (
        <ActionList title={`${data.name} owes`} items={data.their_actions} onOpenNote={onOpenNote} />
      )}
      {data && data.my_actions.length > 0 && (
        <ActionList title="I owe, from meetings with them" items={data.my_actions} onOpenNote={onOpenNote} />
      )}

      {data && data.questions.length > 0 && (
        <section className="mt-brief__section">
          <h2 className="mt-brief__h">Open questions</h2>
          <ul className="mt-brief__list" lang="sr">
            {data.questions.map((q) => (
              <li key={`${q.note_path}:${q.text}`} className="mt-brief__row">
                <span className="mt-brief__text">{q.text}</span>
                <button type="button" className="mt-brief__from" onClick={() => onOpenNote(q.note_path)}>
                  {q.note_title}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </main>
  );
}

function ActionList({
  title,
  items,
  onOpenNote,
}: {
  title: string;
  items: Commitment_Serialize[];
  onOpenNote: (path: string) => void;
}) {
  return (
    <section className="mt-brief__section">
      <h2 className="mt-brief__h">{title}</h2>
      <ul className="mt-brief__list" lang="sr">
        {items.map((c) => (
          <li key={rowKey(c)} className="mt-brief__row">
            <span className="mt-brief__text">{c.text}</span>
            <button type="button" className="mt-brief__from" onClick={() => onOpenNote(c.note_path)}>
              {c.note_title}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
