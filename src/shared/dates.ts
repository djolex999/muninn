/** Date and label helpers for the meetings list and the popover. Pure, so they stay easy to check. */

export type DayGroup = "Today" | "Yesterday" | "Earlier";

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

/** `14:05`, 24-hour. */
export function formatTime(d: Date): string {
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** Whole calendar days from `d` to `now` (0 = same day). */
function daysAgo(d: Date, now: Date): number {
  return Math.round((startOfDay(now) - startOfDay(d)) / 86_400_000);
}

export function dayGroup(d: Date, now: Date): DayGroup {
  const days = daysAgo(d, now);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  return "Earlier";
}

/** `Fri 14 Nov` */
function shortDay(d: Date): string {
  return `${WEEKDAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]}`;
}

/** The popover's second line: `Today, 11:30`, `Yesterday, 16:00`, `Fri 14 Nov, 09:00`. */
export function formatRecent(d: Date, now: Date): string {
  const group = dayGroup(d, now);
  const time = formatTime(d);
  if (group === "Earlier") return `${shortDay(d)}, ${time}`;
  return `${group}, ${time}`;
}

/** The list's second line start: `14:05` for today and yesterday, `Fri` for older notes. */
export function formatListTime(d: Date, now: Date): string {
  return dayGroup(d, now) === "Earlier" ? (WEEKDAYS[d.getDay()] ?? "") : formatTime(d);
}

/** `Tue 17 Nov 2026, 14:05` */
export function formatLongDate(d: Date): string {
  return `${shortDay(d)} ${d.getFullYear()}, ${formatTime(d)}`;
}

export function languageName(code: string): string {
  switch (code) {
    case "sr":
      return "Serbian";
    case "en":
      return "English";
    case "auto":
      return "Auto-detected";
    default:
      return code;
  }
}

/** The chip next to the date; null when no engine produced the summary. */
export function engineLabel(engine: string | null | undefined): string | null {
  if (engine === "claude") return "Summary by Huginn · Claude";
  if (engine === "ollama") return "Summary by Huginn · local";
  return null;
}

/** `3 action items`, or null for none. */
export function actionLabel(count: number): string | null {
  if (count <= 0) return null;
  return count === 1 ? "1 action item" : `${count} action items`;
}
