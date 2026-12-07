import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { commands, type MapCenter, type MapOpenItem } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";

interface Props {
  /** Kept by Meetings, so opening a note and coming back keeps the map where it was. */
  center: MapCenter | null;
  onCenter: (c: MapCenter) => void;
  onOpenNote: (path: string) => void;
  onOpenCommitments: () => void;
  /** "+N more" meetings: the Meetings list, searched for this name (a text match). */
  onSearchMeetings: (text: string) => void;
  /** Back to the whole map. */
  onBack: () => void;
}

const W = 760;
const ROW = 68;
const TOP = 84;
const COL_W = 250;
const LEFT_X = 16;
const RIGHT_X = W - COL_W - 16;
const CENTER_W = 160;
/** Rough width of one 12 px character, for fitting chips into the column. */
const CHIP_CHAR = 7;
const CHIP_GAP = 14;

function cut(s: string, max: number): string {
  return s.length <= max ? s : `${s.slice(0, max - 1)}…`;
}

function shortDate(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

function openLabel(o: MapOpenItem): string {
  return o.kind === "Question" ? `? ${o.text}` : o.text;
}

/** Chips that fit in the meeting column, and how many did not. */
function fitChips(names: string[]): { shown: { name: string; x: number }[]; hidden: number } {
  const shown: { name: string; x: number }[] = [];
  let x = LEFT_X + 12;
  const limit = LEFT_X + COL_W - 12;
  for (const name of names) {
    const label = cut(name, 14);
    const w = label.length * CHIP_CHAR;
    if (x + w > limit) break;
    shown.push({ name, x });
    x += w + CHIP_GAP;
  }
  return { shown, hidden: names.length - shown.length };
}

function useDebounced(value: string, ms: number): string {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = window.setTimeout(() => setV(value), ms);
    return () => window.clearTimeout(id);
  }, [value, ms]);
  return v;
}

/**
 * The meeting map (spec 2026-11-26): one person or hand-set project in the middle, their newest
 * meetings on the left, what is still open with them on the right. Built from the index only.
 */
export function MapPane({ center, onCenter, onOpenNote, onOpenCommitments, onSearchMeetings, onBack }: Props) {
  const client = useQueryClient();
  const indexError = useIndexRefresh();
  const [query, setQuery] = useState("");
  const searched = useDebounced(query, 200);

  // Everyone (for the default center and the empty state) and the current search.
  const all = useQuery({ queryKey: [INDEX_KEY, "map", "centers", ""], queryFn: () => commands.mapCenters("") });
  const search = useQuery({
    queryKey: [INDEX_KEY, "map", "centers", searched],
    queryFn: () => commands.mapCenters(searched),
    enabled: searched !== "",
  });
  const active = center ?? all.data?.[0] ?? null;
  // Keyed by the center: a late answer for another person never shows here (review I3).
  const view = useQuery({
    queryKey: [INDEX_KEY, "map", "view", active?.kind ?? "", active?.name ?? ""],
    queryFn: () => commands.mapFor(active as MapCenter),
    enabled: active !== null,
  });

  const tick = useMutation({
    mutationFn: (o: MapOpenItem) =>
      commands.tickCommitment(o.note_path, o.line_no ?? 0, o.action_text ?? "", true),
    onSettled: () => client.invalidateQueries({ queryKey: [INDEX_KEY] }),
  });

  const focus = (name: string, kind: MapCenter["kind"] = "Person") => onCenter({ kind, name, meetings: 0 });

  const onOpenItem = (o: MapOpenItem) => {
    if (o.kind === "Action" && o.line_no != null && o.action_text != null) tick.mutate(o);
    else onOpenNote(o.note_path);
  };

  const error =
    indexError ??
    (all.error ? describeError(all.error) : null) ??
    (view.error ? describeError(view.error) : null) ??
    (tick.error ? describeError(tick.error) : null);

  const v = view.data ?? null;
  const rows = v === null ? 1 : Math.max(v.meetings.length, v.open.length, 1);
  const height = TOP + rows * ROW + 24;
  const cy = TOP + (rows * ROW) / 2;
  const cx = W / 2;
  const rowY = (i: number) => TOP + i * ROW + ROW / 2;

  return (
    <main className="mt-map">
      <header className="mt-map__head">
        <button className="mt-map__link" onClick={onBack}>
          ← Whole map
        </button>
        <h1 className="mt-map__title">Map</h1>
        <input
          className="mt-map__search"
          type="search"
          placeholder="Ana, Project Atlas…"
          aria-label="Find a person or project"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </header>

      {searched !== "" && search.data !== undefined && (
        <div className="mt-map__results">
          {search.data.length === 0 && <span className="mt-map__muted">No matches.</span>}
          {search.data.map((c) => (
            <button key={`${c.kind}-${c.name}`} className="mt-map__result" onClick={() => onCenter(c)}>
              {c.name} <span className="mt-map__muted">{c.meetings}</span>
            </button>
          ))}
        </div>
      )}

      {error !== null && <p className="mt-map__error">{error}</p>}

      {all.data !== undefined && all.data.length === 0 && (
        <p className="mt-map__empty">
          Names come from calendar invites and voices you renamed after a call. None yet.
        </p>
      )}

      {v !== null && (
        <svg className="mt-map__svg" viewBox={`0 0 ${W} ${height}`} role="img" aria-label={`Map of ${v.center.name}`}>
          {v.project != null && (
            <>
              <line className="mt-map__edge" x1={cx} y1={56} x2={cx} y2={cy - 28} />
              <g className="mt-map__node mt-map__node--center" onClick={() => focus(v.project ?? "", "Project")}>
                <rect x={cx - 80} y={12} width={160} height={44} rx={8} />
                <text x={cx} y={34} textAnchor="middle" dominantBaseline="central">
                  {cut(v.project ?? "", 20)}
                </text>
              </g>
            </>
          )}

          {v.meetings.map((m, i) => (
            <line key={`e-m-${m.path}`} className="mt-map__edge" x1={cx - CENTER_W / 2} y1={cy} x2={LEFT_X + COL_W} y2={rowY(i)} />
          ))}
          {v.open.map((o, i) => (
            <line key={`e-o-${o.note_path}-${i}`} className="mt-map__edge" x1={cx + CENTER_W / 2} y1={cy} x2={RIGHT_X} y2={rowY(i)} />
          ))}

          <g className="mt-map__center">
            <rect x={cx - CENTER_W / 2} y={cy - 28} width={CENTER_W} height={56} rx={8} />
            <text x={cx} y={cy - 8} textAnchor="middle" dominantBaseline="central" className="mt-map__strong">
              {cut(v.center.name, 20)}
            </text>
            <text x={cx} y={cy + 12} textAnchor="middle" dominantBaseline="central" className="mt-map__muted">
              {v.center.meetings} {v.center.meetings === 1 ? "meeting" : "meetings"}
            </text>
          </g>

          {v.meetings.map((m, i) => {
            const y = rowY(i);
            const chips = fitChips(m.people);
            const lastX = chips.shown.at(-1) ?? null;
            return (
              <g key={m.path}>
                <g className="mt-map__node mt-map__node--meeting" onClick={() => onOpenNote(m.path)}>
                  <rect x={LEFT_X} y={y - 26} width={COL_W} height={52} rx={8} />
                  <text x={LEFT_X + 12} y={y - 10} dominantBaseline="central">
                    {cut(m.title, 22)} · {shortDate(m.date_iso)}
                  </text>
                </g>
                {chips.shown.map((c) => (
                  <text key={c.name} x={c.x} y={y + 12} dominantBaseline="central" className="mt-map__chip" onClick={() => focus(c.name)}>
                    {cut(c.name, 14)}
                  </text>
                ))}
                {chips.hidden > 0 && lastX !== null && (
                  <text
                    x={lastX.x + cut(lastX.name, 14).length * CHIP_CHAR + 6}
                    y={y + 12}
                    dominantBaseline="central"
                    className="mt-map__muted"
                  >
                    +{chips.hidden}
                  </text>
                )}
              </g>
            );
          })}

          {v.open.map((o, i) => {
            const y = rowY(i);
            return (
              <g key={`${o.note_path}-${o.line_no ?? "q"}-${i}`} className="mt-map__node mt-map__node--open" onClick={() => onOpenItem(o)}>
                <title>{o.kind === "Action" ? "Click to mark done" : `Open "${o.note_title}"`}</title>
                <rect x={RIGHT_X} y={y - 26} width={COL_W} height={52} rx={8} />
                <text x={RIGHT_X + 12} y={y - 8} dominantBaseline="central">
                  {cut(openLabel(o), 30)}
                </text>
                <text x={RIGHT_X + 12} y={y + 12} dominantBaseline="central" className="mt-map__muted">
                  {o.overdue_days != null ? `${o.overdue_days} d overdue · ` : ""}
                  {cut(o.note_title, 24)}
                </text>
              </g>
            );
          })}
        </svg>
      )}

      {v !== null && (v.more_meetings > 0 || v.more_open > 0) && (
        <div className="mt-map__more">
          {v.more_meetings > 0 && (
            <button className="mt-map__link" title="Text match" onClick={() => onSearchMeetings(v.center.name)}>
              +{v.more_meetings} more meetings
            </button>
          )}
          {v.more_open > 0 && (
            <button className="mt-map__link" onClick={onOpenCommitments}>
              +{v.more_open} more open
            </button>
          )}
        </div>
      )}
    </main>
  );
}
