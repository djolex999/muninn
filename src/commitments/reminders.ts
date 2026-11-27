import type { AddReport } from "../bindings";

export const REMINDERS_KEY = "reminders-sent";

export const REMINDERS_DENIED =
  "Muninn has no access to Reminders. Turn it on in System Settings > Privacy & Security > Reminders, then click again.";

/** What to tell the user after an "Add to Reminders" click, or null when nothing needs saying. */
export function reminderNotice(r: AddReport): string | null {
  if (r.access === "Denied") return REMINDERS_DENIED;
  if (r.access === "NotDetermined") return "Allow Reminders in the macOS dialog, then click again.";
  if (r.added === 0 && r.already_there > 0) return "Already in Reminders";
  if (r.added === 0) return "No open actions of yours to add.";
  return r.already_there > 0
    ? `Added ${r.added} to Reminders (${r.already_there} already there)`
    : `Added ${r.added} to Reminders`;
}
