import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useRef, useState, type KeyboardEvent } from "react";
import { commands } from "../bindings";
import { describeError } from "../popover/useRecorder";

const PROJECTS_KEY = "projects";
/** Same limit as `PROJECT_MAX_CHARS` in Rust, which cuts longer names. */
const MAX_CHARS = 80;
/** Width of `.mt-project__pop` in meetings.css, plus a margin to the window edge. */
const LIST_SPACE = 256;

interface Choice {
  label: string;
  project: string | null;
}

/** "Game Jam", "game_jam" and "game-jam" are one project: Vir compares names the same way. */
function projectKey(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "");
}

/** What the list offers for the typed text: known projects, then a new one, then clearing. */
function choicesFor(typed: string, known: string[], current: string | null): Choice[] {
  const name = typed.trim();
  const key = projectKey(name);
  const same = (p: string) => (key === "" ? p === name : projectKey(p) === key);
  const matches = known
    .filter((p) => name === "" || same(p) || (key !== "" && projectKey(p).includes(key)))
    // The project with exactly this name first, so Enter picks it.
    .sort((a, b) => Number(same(b)) - Number(same(a)));
  const choices: Choice[] = matches.map((p) => ({ label: p, project: p }));
  if (name !== "" && !known.some(same)) choices.push({ label: `Create "${name}"`, project: name });
  if (name === "" && current !== null) choices.push({ label: "Clear project", project: null });
  return choices;
}

/** The note's project; click it to pick one used in other notes, type a new one, or clear it. */
export function ProjectPicker({
  path,
  project,
  onSaved,
}: {
  path: string;
  project: string | null;
  onSaved: () => Promise<void>;
}) {
  const client = useQueryClient();
  const listId = useId();
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [alignRight, setAlignRight] = useState(false);
  const [typed, setTyped] = useState("");
  // -1: nothing highlighted, so Enter on the untouched field picks nothing.
  const [active, setActive] = useState(-1);
  const known = useQuery({ queryKey: [PROJECTS_KEY], queryFn: () => commands.listProjects(), enabled: open });
  const save = useMutation({
    mutationFn: (next: string | null) => commands.setNoteProject(path, next),
    onSuccess: async () => {
      await onSaved();
      await client.invalidateQueries({ queryKey: [PROJECTS_KEY] });
    },
  });
  const choices = choicesFor(typed, known.data ?? [], project);
  const error = save.error ?? known.error;

  const toggle = () => {
    save.reset();
    const left = button.current?.getBoundingClientRect().left ?? 0;
    setAlignRight(left + LIST_SPACE > window.innerWidth);
    setTyped("");
    setActive(-1);
    setOpen((o) => !o);
  };
  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  const pick = (choice: Choice) => {
    close();
    if (choice.project !== project) save.mutate(choice.project);
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "Enter") {
      e.preventDefault();
      const choice = choices[active];
      if (choice) pick(choice);
      else close();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (choices.length === 0) return;
      const last = choices.length - 1;
      if (e.key === "ArrowDown") setActive((a) => (a >= last ? 0 : a + 1));
      else setActive((a) => (a <= 0 ? last : a - 1));
    }
  };

  return (
    <span className="mt-project">
      <button
        ref={button}
        type="button"
        className="mt-project__btn"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={project === null ? "No project. Set project" : `Project: ${project}. Change project`}
        disabled={save.isPending}
        // Keeps the focus in the open field, so its blur does not close the list before this click.
        onMouseDown={(e) => open && e.preventDefault()}
        onClick={toggle}
      >
        {save.isPending ? "Saving…" : (project ?? "No project")} <span aria-hidden="true">▾</span>
      </button>
      {open && (
        <span className={alignRight ? "mt-project__pop mt-project__pop--right" : "mt-project__pop"}>
          <input
            className="mt-project__input"
            type="text"
            autoFocus
            role="combobox"
            aria-label="Project"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={choices[active] ? `${listId}-${active}` : undefined}
            placeholder="Type a project…"
            maxLength={MAX_CHARS}
            value={typed}
            onChange={(e) => {
              setTyped(e.target.value);
              setActive(e.target.value.trim() === "" ? -1 : 0);
            }}
            onKeyDown={onKeyDown}
            onBlur={() => setOpen(false)}
          />
          <ul className="mt-project__list" id={listId} role="listbox" aria-label="Projects">
            {choices.map((c, i) => (
              <li
                key={c.project ?? ""}
                id={`${listId}-${i}`}
                ref={(el) => {
                  if (i === active) el?.scrollIntoView({ block: "nearest" });
                }}
                role="option"
                aria-selected={i === active}
                className={i === active ? "mt-project__opt mt-project__opt--active" : "mt-project__opt"}
                onMouseDown={(e) => e.preventDefault()}
                onMouseEnter={() => setActive(i)}
                onClick={() => pick(c)}
              >
                {c.label}
                {c.project !== null && c.project === project && <span aria-hidden="true"> ✓</span>}
              </li>
            ))}
          </ul>
        </span>
      )}
      {error && <span className="mt-error"> {describeError(error)}</span>}
    </span>
  );
}
