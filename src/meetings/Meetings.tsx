import { useEffect, useMemo, useRef, useState } from "react";
import { type MapCenter, commands, events, type NoteListItem_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import {
  actionLabel,
  dayGroup,
  formatListTime,
  type DayGroup,
} from "../shared/dates";
import { Commitments } from "../commitments/Commitments";
import { Digest } from "../digest/Digest";
import { hasModKey } from "../shared/platform";
import { followMove, useNotes, useRefreshNotesOnDone } from "../shared/useNotes";
import { AskPane } from "./AskPane";
import { BriefPane } from "./BriefPane";
import { GraphPane } from "./GraphPane";
import { MapPane } from "./MapPane";
import { NoteViewPane } from "./NoteViewPane";
import { PeopleSection } from "./PersonPane";
import "./meetings.css";

const GROUPS: DayGroup[] = ["Today", "Yesterday", "Earlier"];

type Section = "meetings" | "brief" | "people" | "commitments" | "digest" | "ask" | "map";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "meetings", label: "Meetings" },
  { id: "brief", label: "Brief" },
  { id: "people", label: "People" },
  { id: "commitments", label: "Commitments" },
  { id: "digest", label: "Digest" },
  { id: "ask", label: "Ask" },
  { id: "map", label: "Map" },
];

function useDebounced<T>(value: T, ms: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const id = window.setTimeout(() => setDebounced(value), ms);
    return () => window.clearTimeout(id);
  }, [value, ms]);
  return debounced;
}

function subtitle(item: NoteListItem_Serialize, now: Date): string {
  const when = new Date(item.date_iso);
  return [
    formatListTime(when, now),
    `${item.duration_min} min`,
    actionLabel(item.action_count),
    item.summary_engine === "ollama" ? "local summary" : null,
  ]
    .filter((p): p is string => p !== null)
    .join(" · ");
}

export function Meetings() {
  const [search, setSearch] = useState("");
  const query = useDebounced(search, 200);
  const [selected, setSelected] = useState<string | null>(null);
  const [section, setSection] = useState<Section>("meetings");
  // The map's center survives opening a note and coming back (review M7).
  const [mapCenter, setMapCenter] = useState<MapCenter | null>(null);
  // The whole graph by default; one person's meetings and open items when picked from it.
  const [mapMode, setMapMode] = useState<"graph" | "person">("graph");
  const searchRef = useRef<HTMLInputElement>(null);
  // The calendar event the Brief pane shows; null is the next upcoming call.
  const [briefEvent, setBriefEvent] = useState<string | null>(null);
  // The person the People section shows; null is the one met most recently.
  const [person, setPerson] = useState<string | null>(null);
  const notes = useNotes(query);
  useRefreshNotesOnDone((moved) => setSelected((path) => path && followMove(path, moved)));

  // A brief the notification or the popover asked for: read at start, and again when this window
  // is already open.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    const takePending = () =>
      commands.takePendingBrief().then((r) => {
        if (r && !cancelled) {
          setBriefEvent(r.event_id);
          setSection("brief");
        }
      });
    void takePending();
    void events.briefRequested
      .listen(() => void takePending())
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // A note the popover asked for: read it once at start, and again whenever the window is
  // already open and the popover asks for another one.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    const takePending = () =>
      commands.takePendingNote().then((p) => {
        if (p && !cancelled) {
          setSelected(p);
          setSection("meetings");
        }
      });
    void takePending();
    void events.noteRequested
      .listen(() => void takePending())
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // Cmd+F (Ctrl+F on Windows) focuses the search box.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (hasModKey(e) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const items = useMemo(() => notes.data?.items ?? [], [notes.data]);
  // Nothing chosen yet (or the chosen note is not in this list): show the newest.
  const effective = selected !== null && items.some((i) => i.path === selected) ? selected : (items[0]?.path ?? null);

  // Opening a note from Commitments or Digest: show it in Meetings, with no search filtering it out.
  const openNote = (path: string) => {
    setSearch("");
    setSelected(path);
    setSection("meetings");
  };

  const now = new Date();
  const grouped = GROUPS.map((g) => ({
    group: g,
    items: items.filter((i) => dayGroup(new Date(i.date_iso), now) === g),
  })).filter((g) => g.items.length > 0);

  return (
    <div className="meetings">
      <nav className="mt-nav" aria-label="Sections">
        {SECTIONS.map((s) => (
          <button
            key={s.id}
            className={s.id === section ? "mt-nav__item mt-nav__item--active" : "mt-nav__item"}
            aria-current={s.id === section ? "page" : undefined}
            onClick={() => setSection(s.id)}
          >
            {s.label}
          </button>
        ))}
        {/* In the nav, so it is there in every section, not only next to the meeting list. */}
        <button className="mt-nav__item mt-nav__settings" onClick={() => void commands.openWindow("settings")}>
          Settings
        </button>
      </nav>

      {section === "brief" && <BriefPane eventId={briefEvent} onPick={setBriefEvent} onOpenNote={openNote} />}
      {section === "people" && <PeopleSection selected={person} onSelect={setPerson} onOpenNote={openNote} />}
      {section === "commitments" && <Commitments onOpenNote={openNote} />}
      {section === "digest" && (
        <Digest onOpenNote={openNote} onOpenCommitments={() => setSection("commitments")} />
      )}
      {section === "ask" && <AskPane onOpenNote={openNote} />}
      {section === "map" && mapMode === "graph" && (
        <GraphPane
          onOpenNote={openNote}
          onFocusPerson={(name) => {
            setMapCenter({ kind: "Person", name, meetings: 0 });
            setMapMode("person");
          }}
        />
      )}
      {section === "map" && mapMode === "person" && (
        <MapPane
          onBack={() => setMapMode("graph")}
          center={mapCenter}
          onCenter={setMapCenter}
          onOpenNote={openNote}
          onOpenCommitments={() => setSection("commitments")}
          onSearchMeetings={(text) => {
            setSearch(text);
            setSection("meetings");
          }}
        />
      )}
      {section === "meetings" && (
      <>
      <aside className="mt-side">
        <div className="mt-side__top">
          <span className="mt-side__title">Meetings</span>
          <label className="mt-visually-hidden" htmlFor="mt-search">
            Search meetings
          </label>
          <input
            id="mt-search"
            ref={searchRef}
            className="mt-search"
            type="search"
            placeholder="Search notes and transcripts"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>

        <nav className="mt-list" aria-label="Meetings">
          {notes.isError && <p className="mt-error">{describeError(notes.error)}</p>}
          {grouped.map((g) => (
            <div key={g.group} className="mt-group">
              <span className="mt-group__title">{g.group}</span>
              {g.items.map((item) => (
                <button
                  key={item.path}
                  className={item.path === effective ? "mt-item mt-item--active" : "mt-item"}
                  aria-current={item.path === effective ? "page" : undefined}
                  onClick={() => setSelected(item.path)}
                >
                  <span className="mt-item__title">{item.title}</span>
                  <span className="mt-item__sub">{subtitle(item, now)}</span>
                </button>
              ))}
            </div>
          ))}
          {notes.data?.truncated && (
            <p className="mt-hint">Showing the newest 500 notes. Search to narrow it down.</p>
          )}
        </nav>

      </aside>

      {effective !== null ? (
        <NoteViewPane
          key={effective}
          path={effective}
          onOpenPerson={(name) => {
            setPerson(name);
            setSection("people");
          }}
        />
      ) : (
        <main className="mt-note">
          <EmptyState
            loading={notes.isPending}
            folder={notes.data?.folder ?? ""}
            folderExists={notes.data?.folder_exists ?? true}
            query={query.trim()}
            skipped={notes.data?.skipped ?? 0}
          />
        </main>
      )}
      </>
      )}
    </div>
  );
}

function EmptyState(props: {
  loading: boolean;
  folder: string;
  folderExists: boolean;
  query: string;
  skipped: number;
}) {
  if (props.loading) return <p className="mt-empty">Loading…</p>;
  if (!props.folderExists) {
    return (
      <p className="mt-empty">
        The notes folder does not exist yet: <code>{props.folder}</code>. Muninn creates it when the
        first note is written. You can change the folder in Settings.
      </p>
    );
  }
  if (props.query !== "") {
    return <p className="mt-empty">No notes match “{props.query}”.</p>;
  }
  return (
    <p className="mt-empty">
      No notes in <code>{props.folder}</code> yet. Record a meeting and its note appears here.
      {props.skipped > 0 && ` ${props.skipped} file(s) in the folder could not be read as notes.`}
    </p>
  );
}
