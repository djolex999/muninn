import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { commands, type AppError, type CommitmentTab, type Commitment_Serialize } from "../bindings";
import { describeError } from "../popover/useRecorder";
import { belgradeToday, commitmentStatus, formatDueDate } from "../shared/format";
import { INDEX_KEY, useIndexRefresh } from "../shared/useIndex";
import { REMINDERS_KEY, reminderNotice } from "./reminders";
import "./commitments.css";

const TABS: { tab: CommitmentTab; label: string; counted: boolean }[] = [
  { tab: "IOwe", label: "I owe", counted: true },
  { tab: "TheyOwe", label: "They owe", counted: true },
  { tab: "Done", label: "Done", counted: false },
];

const listKey = (tab: CommitmentTab) => [INDEX_KEY, "commitments", tab] as const;
const rowKey = (c: Commitment_Serialize) => `${c.note_path}:${c.line_no}`;

/** Who owns a commitment, as the list shows it: `Ja`, `Oni`, a name, or `Other` for a free line. */
function ownerLabel(c: Commitment_Serialize): string {
  if (c.owner === "me") return "Ja";
  if (c.owner === "oni") return "Oni";
  return c.owner_name ?? "Other";
}

function isStale(e: unknown): boolean {
  return (e as Partial<AppError> | null)?.kind === "StaleAction";
}

interface TickVars {
  commitment: Commitment_Serialize;
  tab: CommitmentTab;
}

export function Commitments({ onOpenNote }: { onOpenNote: (path: string) => void }) {
  const client = useQueryClient();
  const [tab, setTab] = useState<CommitmentTab>("IOwe");
  const [notice, setNotice] = useState<string | null>(null);
  const [who, setWho] = useState<string | null>(null);
  const indexError = useIndexRefresh();

  const results = useQueries({
    queries: TABS.map((t) => ({
      queryKey: listKey(t.tab),
      queryFn: () => commands.listCommitments(t.tab),
    })),
  });
  const active = results[TABS.findIndex((t) => t.tab === tab)];
  const allRows = active?.data ?? [];
  // "I owe" is all Ja; the other tabs can be narrowed to one owner (Oni, a name).
  const showWho = tab !== "IOwe";
  const owners = showWho ? [...new Set(allRows.map(ownerLabel))] : [];
  const activeWho = who !== null && owners.includes(who) ? who : null;
  const rows = activeWho === null ? allRows : allRows.filter((c) => ownerLabel(c) === activeWho);

  const tick = useMutation({
    mutationFn: ({ commitment }: TickVars) =>
      commands.tickCommitment(commitment.note_path, commitment.line_no, commitment.text, !commitment.done),
    // The row leaves this tab at once; the other tabs catch up when the lists are refetched.
    onMutate: async ({ commitment, tab: from }) => {
      setNotice(null);
      await client.cancelQueries({ queryKey: listKey(from) });
      const previous = client.getQueryData<Commitment_Serialize[]>(listKey(from));
      client.setQueryData<Commitment_Serialize[]>(listKey(from), (old) =>
        old?.filter((r) => rowKey(r) !== rowKey(commitment)),
      );
      return { previous, from };
    },
    onError: (e, _vars, context) => {
      if (context) client.setQueryData(listKey(context.from), context.previous);
      setNotice(
        isStale(e)
          ? "That item changed in the note, so the list was refreshed. Tick it again if it is still there."
          : `Could not update the note: ${describeError(e)}`,
      );
    },
    onSettled: () => client.invalidateQueries({ queryKey: [INDEX_KEY] }),
  });

  // Only your own open actions can go to Reminders; ask which of them already did.
  const mineOpen = rows.filter((c) => c.owner === "me" && !c.done);
  const minePaths = [...new Set(mineOpen.map((c) => c.note_path))].sort();
  const sent = useQuery({
    queryKey: [REMINDERS_KEY, minePaths],
    queryFn: () => commands.remindersSent(minePaths),
    enabled: minePaths.length > 0,
  });
  const sentKeys = new Set((sent.data ?? []).map((s) => `${s.note_path}:${s.line_no}`));
  const remind = useMutation({
    mutationFn: (c: Commitment_Serialize) => commands.addToReminders(c.note_path, c.line_no),
    onMutate: () => setNotice(null),
    onSuccess: async (report) => {
      setNotice(reminderNotice(report));
      await client.invalidateQueries({ queryKey: [REMINDERS_KEY] });
    },
    onError: (e) => setNotice(`Could not add to Reminders: ${describeError(e)}`),
  });

  const today = belgradeToday(new Date());

  return (
    <main className="cm">
      <header className="cm__head">
        <div className="cm__titles">
          <h1 className="cm__title">Commitments</h1>
          <span className="cm__sub">Every action item from every note. Ticking here updates the note.</span>
        </div>
        <div className="cm__tabs" role="tablist" aria-label="Filter">
          {TABS.map((t, i) => {
            const n = results[i]?.data?.length;
            const label = t.counted && n !== undefined ? `${t.label} · ${n}` : t.label;
            return (
              <button
                key={t.tab}
                role="tab"
                aria-selected={t.tab === tab}
                className={t.tab === tab ? "cm__tab cm__tab--active" : "cm__tab"}
                onClick={() => setTab(t.tab)}
              >
                {label}
              </button>
            );
          })}
        </div>
      </header>

      {owners.length > 1 && (
        <div className="cm__who" role="group" aria-label="Owner">
          {[null, ...owners].map((o) => (
            <button
              key={o ?? "all"}
              className={o === activeWho ? "cm__tab cm__tab--active" : "cm__tab"}
              aria-pressed={o === activeWho}
              onClick={() => setWho(o)}
            >
              {o ?? "Everyone"}
            </button>
          ))}
        </div>
      )}

      {indexError !== null && <p className="cm__error">Could not read the notes folder: {indexError}</p>}
      {active?.isError && <p className="cm__error">{describeError(active.error)}</p>}
      {notice !== null && (
        <p className="cm__notice" role="status">
          {notice}
        </p>
      )}

      {active?.isPending && <p className="cm__empty">Loading…</p>}
      {active?.isSuccess && rows.length === 0 && (
        <p className="cm__empty">{tab === "Done" ? "Nothing done yet." : "Nothing owed."}</p>
      )}
      {rows.length > 0 && (
        <div className="cm__table-wrap">
          <table className="cm__table">
            <thead>
              <tr>
                <th scope="col" className="cm__check">
                  <span className="mt-visually-hidden">Done</span>
                </th>
                {showWho && <th scope="col">Who</th>}
                <th scope="col">Commitment</th>
                <th scope="col">From meeting</th>
                <th scope="col">Due</th>
                <th scope="col">Status</th>
                <th scope="col">
                  <span className="mt-visually-hidden">Reminders</span>
                </th>
              </tr>
            </thead>
            <tbody lang="sr">
              {rows.map((c) => {
                const status = commitmentStatus(c, today);
                return (
                  <tr key={rowKey(c)}>
                    <td className="cm__check">
                      <input
                        type="checkbox"
                        aria-label={c.done ? "Mark not done" : "Mark done"}
                        checked={c.done}
                        disabled={tick.isPending}
                        onChange={() => tick.mutate({ commitment: c, tab })}
                      />
                    </td>
                    {showWho && <td className="cm__who-cell">{ownerLabel(c)}</td>}
                    <td className="cm__text">{c.text}</td>
                    <td>
                      <button className="cm__link" onClick={() => onOpenNote(c.note_path)}>
                        {c.note_title}
                      </button>
                    </td>
                    <td className={c.due_iso === null ? "cm__due cm__due--none" : "cm__due"}>
                      {c.due_iso === null ? "No date" : formatDueDate(c.due_iso)}
                    </td>
                    <td>
                      <span className={`cm__status cm__status--${status.kind}`}>{status.label}</span>
                    </td>
                    <td className="cm__remind-cell">
                      {c.owner === "me" && !c.done && (
                        sentKeys.has(rowKey(c)) ? (
                          <span className="cm__remind cm__remind--done">In Reminders</span>
                        ) : (
                          <button
                            className="cm__remind"
                            disabled={remind.isPending}
                            onClick={() => remind.mutate(c)}
                          >
                            Add to Reminders
                          </button>
                        )
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </main>
  );
}
