/**
 * Pure helpers for the Enhanced view. No DOM, no React. The summary the model wrote carries
 * `<!--L:n-->` after every item that comes from my line number n (1-based, in the order of
 * `## Moje beleške`). This file reads those markers back and groups the items per line.
 *
 * Worked examples (there is no test runner; `pnpm tsc --noEmit` is the check):
 *
 * 1. Grouping. myNotes = [{ts_s: 192, text: "probni zadatak"}, {ts_s: 460, text: "dizajn"}]
 *    summaryMd =
 *      "## Sažetak\n\nTim ima tri osobe. <!--L:1-->\n\n## Odluke\n- Dizajn je ključan <!--L:2-->\n- Nema.\n"
 *    groupByLine(summaryMd, myNotes) gives
 *      lines[0].items = [{section: "Sažetak", text: "Tim ima tri osobe."}]
 *      lines[1].items = [{section: "Odluke", text: "Dizajn je ključan"}]
 *      unmarked      = [{section: "Odluke", text: "Nema."}]
 *      hasMarkers    = true
 *    Markers never appear in `text`.
 *
 * 2. Action as a checkbox. "- [ ] Ja: pošaljem CV (rok: 2026-11-20) <!--L:3-->" becomes
 *      {section: "Akcije", checkbox: "open", text: "Ja: pošaljem CV (rok: 2026-11-20)", lines: [3]}
 *
 * 3. Moment quote. "> Oni: \"Kako razmišljaš kad pukne produkcija?\" <!--L:4-->" becomes
 *      {quote: true, text: "Oni: \"Kako razmišljaš kad pukne produkcija?\"", lines: [4]}
 *
 * 4. The model omitted every marker: hasMarkers = false, every line has items = [], and all
 *    items are in `unmarked`, still remembering their section (the five headings are never lost).
 *
 * 5. A marker that points outside my lines (L:9 with 4 lines) is ignored: the item is unmarked.
 *    One item may point at several lines (<!--L:1--><!--L:2-->): it is listed under each.
 *
 * 6. A paragraph with markers inside is split after each marker run:
 *      "Prvo. <!--L:1--> Drugo. <!--L:2--> Treće."  ->  "Prvo." (1), "Drugo." (2), "Treće." (unmarked)
 *
 * 7. lineAtOrBefore(["00:00", "00:05", "01:00"], 61) is 2; (…, 3) is 0 (the line at or just
 *    before; the first line when the time is earlier than every line).
 */

import type { ParsedNoteLine_Serialize } from "../bindings";

export interface SummaryItem {
  /** The `## ` heading the item sits under, or null before the first heading. */
  section: string | null;
  /** Display text, markers removed. */
  text: string;
  /** `- [ ]` is "open", `- [x]` is "done", anything else is null. */
  checkbox: "open" | "done" | null;
  /** A `> ` block (a marked moment's quote). */
  quote: boolean;
  /** Line numbers from the markers, as found (1-based, may be out of range). */
  lines: number[];
}

export interface LineGroup {
  /** Position in `myNotes`, 0-based (the marker number is index + 1). */
  index: number;
  line: ParsedNoteLine_Serialize;
  items: SummaryItem[];
}

export interface Grouped {
  lines: LineGroup[];
  /** Items without a usable marker, in summary order. */
  unmarked: SummaryItem[];
  /** True when the summary contains at least one marker. */
  hasMarkers: boolean;
}

const MARKER_SOURCE = String.raw`<!--\s*L:\s*(\d+)\s*-->`;

/** The summary with every `<!--L:n-->` removed (for the plain Summary view). */
export function stripMarkers(markdown: string): string {
  return markdown.replace(new RegExp(String.raw`[ \t]*${MARKER_SOURCE}`, "g"), "");
}

function markerNumbers(text: string): number[] {
  return Array.from(text.matchAll(new RegExp(MARKER_SOURCE, "g")), (m) => Number(m[1]));
}

interface Open {
  kind: "list" | "quote" | "para";
  lines: string[];
}

const LIST = /^\s*(?:[-*+]|\d+[.)])\s+(.*)$/;
const CHECKBOX = /^\[( |x|X)\]\s+/;
const QUOTE = /^\s*>\s?(.*)$/;

/** Every item of the summary: list items, `>` blocks and paragraphs, each with its section. */
export function parseSummaryItems(markdown: string): SummaryItem[] {
  const items: SummaryItem[] = [];
  let section: string | null = null;
  // `as`: flush() resets this from inside a closure, which control-flow narrowing cannot see.
  let open = null as Open | null;

  const push = (text: string, nums: number[], checkbox: SummaryItem["checkbox"], quote: boolean) => {
    const clean = text.replace(new RegExp(String.raw`\s*${MARKER_SOURCE}`, "g"), "").trim();
    if (clean === "") {
      // A marker on a line of its own belongs to the item before it.
      const prev = items[items.length - 1];
      if (nums.length > 0 && prev !== undefined && prev.section === section) {
        prev.lines.push(...nums);
      }
      return;
    }
    items.push({ section, text: clean, checkbox, quote, lines: nums });
  };

  const flush = () => {
    if (open === null) return;
    const raw = open.lines.join("\n");
    if (open.kind === "list") {
      const box = CHECKBOX.exec(raw);
      const body = box ? raw.slice(box[0].length) : raw;
      const checkbox = box === null ? null : box[1] === " " ? "open" : "done";
      push(body, markerNumbers(raw), checkbox, false);
    } else if (open.kind === "quote") {
      push(raw, markerNumbers(raw), null, true);
    } else {
      // Split a paragraph after each run of markers; text after the last run is unmarked.
      const parts = raw.split(new RegExp(String.raw`((?:\s*${MARKER_SOURCE})+)`));
      // split() with capture groups interleaves: text, marker run, <inner group>, text, ...
      // The inner (\d+) group makes the stride three.
      for (let i = 0; i < parts.length; i += 3) {
        const text = parts[i] ?? "";
        const run = parts[i + 1] ?? "";
        push(text, markerNumbers(run), null, false);
      }
    }
    open = null;
  };

  for (const line of markdown.split("\n")) {
    if (line.startsWith("## ")) {
      flush();
      section = line.slice(3).trim();
      continue;
    }
    if (line.trim() === "") {
      flush();
      continue;
    }
    const list = LIST.exec(line);
    if (list !== null) {
      flush();
      open = { kind: "list", lines: [list[1] ?? ""] };
      continue;
    }
    const quote = QUOTE.exec(line);
    if (quote !== null) {
      if (open !== null && open.kind === "quote") {
        open.lines.push(quote[1] ?? "");
      } else {
        flush();
        open = { kind: "quote", lines: [quote[1] ?? ""] };
      }
      continue;
    }
    if (open !== null && open.kind === "list" && /^\s+/.test(line)) {
      open.lines.push(line.trim());
    } else if (open !== null && open.kind === "para") {
      open.lines.push(line);
    } else {
      flush();
      open = { kind: "para", lines: [line] };
    }
  }
  flush();
  return items;
}

/** Groups the summary's items under my lines by their `<!--L:n-->` markers. */
export function groupByLine(summaryMd: string, myNotes: readonly ParsedNoteLine_Serialize[]): Grouped {
  const items = parseSummaryItems(summaryMd);
  const lines: LineGroup[] = myNotes.map((line, index) => ({ index, line, items: [] }));
  const unmarked: SummaryItem[] = [];
  for (const item of items) {
    const valid = Array.from(new Set(item.lines.filter((n) => n >= 1 && n <= myNotes.length)));
    if (valid.length === 0) {
      unmarked.push(item);
      continue;
    }
    for (const n of valid) lines[n - 1]?.items.push(item);
  }
  return { lines, unmarked, hasMarkers: items.some((i) => i.lines.length > 0) };
}

export interface SectionItems {
  section: string | null;
  items: SummaryItem[];
}

/** Items grouped by the heading they sit under, in summary order. */
export function groupBySection(items: readonly SummaryItem[]): SectionItems[] {
  const out: SectionItems[] = [];
  for (const item of items) {
    const last = out[out.length - 1];
    if (last !== undefined && last.section === item.section) last.items.push(item);
    else out.push({ section: item.section, items: [item] });
  }
  return out;
}

/** `mm:ss` or `h:mm:ss` to seconds, or null when it is not a clock. */
export function parseClock(ts: string): number | null {
  const m = /^(?:(\d+):)?(\d{1,3}):(\d{2})$/.exec(ts.trim());
  if (m === null) return null;
  return Number(m[1] ?? 0) * 3600 + Number(m[2]) * 60 + Number(m[3]);
}

/** Index of the transcript line at or just before `seconds`; the first line if none is. */
export function lineAtOrBefore(stamps: readonly string[], seconds: number): number {
  let best = 0;
  stamps.forEach((ts, i) => {
    const s = parseClock(ts);
    if (s !== null && s <= seconds) best = i;
  });
  return best;
}
