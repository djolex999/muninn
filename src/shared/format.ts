/**
 * Date and label helpers for the Commitments and Digest views. Pure. Instants (RFC 3339 from the
 * backend) are shown in Europe/Belgrade; date-only strings (`2026-11-16`, a due date or a week
 * edge) are calendar dates and are formatted without any time zone shift.
 */

const ZONE = "Europe/Belgrade";
const DAY_MS = 86_400_000;

const instantDay = new Intl.DateTimeFormat("en-GB", { timeZone: ZONE, weekday: "short" });
const instantParts = new Intl.DateTimeFormat("en-CA", {
  timeZone: ZONE,
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
});
const calendarDay = new Intl.DateTimeFormat("en-GB", {
  timeZone: "UTC",
  weekday: "short",
  day: "numeric",
  month: "short",
});
const calendarDayNoMonth = new Intl.DateTimeFormat("en-GB", {
  timeZone: "UTC",
  weekday: "short",
  day: "numeric",
});
const calendarYear = new Intl.DateTimeFormat("en-GB", { timeZone: "UTC", year: "numeric" });
const calendarMonth = new Intl.DateTimeFormat("en-GB", { timeZone: "UTC", month: "short" });

/** A `YYYY-MM-DD` string as the UTC midnight of that calendar date (NaN-safe: null when invalid). */
function calendarDate(iso: string): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return null;
  const d = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])));
  return Number.isNaN(d.getTime()) ? null : d;
}

/** Today's calendar date in Belgrade, `YYYY-MM-DD`. */
export function belgradeToday(now: Date): string {
  // en-CA formats as YYYY-MM-DD.
  return instantParts.format(now);
}

/** Whole days from `fromIso` to `toIso` (both `YYYY-MM-DD`); positive when `toIso` is later. */
export function daysBetween(fromIso: string, toIso: string): number {
  const a = calendarDate(fromIso);
  const b = calendarDate(toIso);
  if (!a || !b) return 0;
  return Math.round((b.getTime() - a.getTime()) / DAY_MS);
}

/** `YYYY-MM-DD` moved by `days` (calendar arithmetic, no DST involved). */
export function addDays(iso: string, days: number): string {
  const d = calendarDate(iso);
  if (!d) return iso;
  return new Date(d.getTime() + days * DAY_MS).toISOString().slice(0, 10);
}

/** `Mon 16 Nov` for a date-only string; the input itself if it is not one. */
export function formatDueDate(iso: string): string {
  const d = calendarDate(iso);
  return d ? calendarDay.format(d).replace(",", "") : iso;
}

/** `Tue`, the weekday of an instant in Belgrade. */
export function formatWeekday(instantIso: string): string {
  const d = new Date(instantIso);
  return Number.isNaN(d.getTime()) ? "" : instantDay.format(d);
}

/** `Tue 17 Nov`, an instant's calendar day in Belgrade. */
export function formatInstantDay(instantIso: string): string {
  const d = new Date(instantIso);
  if (Number.isNaN(d.getTime())) return "";
  return formatDueDate(instantParts.format(d));
}

/** `Mon 9 to Sun 15 Nov 2026`; both months and years are written when the week crosses them. */
export function formatWeekRange(startIso: string, endIso: string): string {
  const s = calendarDate(startIso);
  const e = calendarDate(endIso);
  if (!s || !e) return `${startIso} to ${endIso}`;
  const sameYear = calendarYear.format(s) === calendarYear.format(e);
  const sameMonth = sameYear && calendarMonth.format(s) === calendarMonth.format(e);
  const clean = (t: string) => t.replace(",", "");
  if (sameMonth) {
    return `${clean(calendarDayNoMonth.format(s))} to ${clean(calendarDay.format(e))} ${calendarYear.format(e)}`;
  }
  if (sameYear) {
    return `${clean(calendarDay.format(s))} to ${clean(calendarDay.format(e))} ${calendarYear.format(e)}`;
  }
  return `${clean(calendarDay.format(s))} ${calendarYear.format(s)} to ${clean(calendarDay.format(e))} ${calendarYear.format(e)}`;
}

function plural(n: number, one: string, many: string): string {
  return n === 1 ? `1 ${one}` : `${n} ${many}`;
}

export type StatusKind = "overdue" | "today" | "soon" | "open" | "done";

/** The Status column: `Overdue 2 days`, `Today`, `In 2 days`, `Open` (no date), `Done`. */
export function commitmentStatus(
  c: { done: boolean; due_iso: string | null; overdue_days: number | null },
  todayIso: string,
): { label: string; kind: StatusKind } {
  if (c.done) return { label: "Done", kind: "done" };
  if (c.overdue_days !== null) {
    return { label: `Overdue ${plural(c.overdue_days, "day", "days")}`, kind: "overdue" };
  }
  if (c.due_iso === null) return { label: "Open", kind: "open" };
  const days = daysBetween(todayIso, c.due_iso);
  if (days <= 0) return { label: "Today", kind: "today" };
  return { label: `In ${plural(days, "day", "days")}`, kind: "soon" };
}

/** `Tue · 38 min · 4 actions`; `Fri · in person · 51 min`. Zero actions are left out. */
export function meetingMeta(m: {
  date_iso: string;
  duration_min: number;
  mode: string | null;
  action_count: number;
}): string {
  const inPerson = m.mode !== null && /person/i.test(m.mode);
  return [
    formatWeekday(m.date_iso),
    inPerson ? "in person" : null,
    `${m.duration_min} min`,
    m.action_count > 0 ? plural(m.action_count, "action", "actions") : null,
  ]
    .filter((p): p is string => p !== null && p !== "")
    .join(" · ");
}

export interface SnippetPart {
  text: string;
  match: boolean;
}

const MATCH_START = "\u0001";
const MATCH_END = "\u0002";

/** Splits a search snippet at the markers the backend puts around the matched words. */
export function snippetParts(snippet: string): SnippetPart[] {
  const parts: SnippetPart[] = [];
  let rest = snippet;
  while (rest !== "") {
    const start = rest.indexOf(MATCH_START);
    if (start === -1) {
      parts.push({ text: rest, match: false });
      break;
    }
    if (start > 0) parts.push({ text: rest.slice(0, start), match: false });
    const after = rest.slice(start + 1);
    const end = after.indexOf(MATCH_END);
    if (end === -1) {
      parts.push({ text: after, match: true });
      break;
    }
    parts.push({ text: after.slice(0, end), match: true });
    rest = after.slice(end + 1);
  }
  return parts;
}
