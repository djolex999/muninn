export interface Section {
  /** The `## ` heading text, or null for text before the first heading. */
  heading: string | null;
  /** Markdown under the heading, without the heading line. */
  body: string;
}

/** Splits a summary at its `## ` headings so single sections can be styled or copied. */
export function splitSections(markdown: string): Section[] {
  const sections: Section[] = [];
  let current: { heading: string | null; lines: string[] } = { heading: null, lines: [] };
  const flush = () => {
    const body = current.lines.join("\n").trim();
    if (current.heading !== null || body !== "") {
      sections.push({ heading: current.heading, body });
    }
  };
  for (const line of markdown.split("\n")) {
    if (line.startsWith("## ")) {
      flush();
      current = { heading: line.slice(3).trim(), lines: [] };
    } else {
      current.lines.push(line);
    }
  }
  flush();
  return sections;
}

/** The follow-up email section gets a Copy button. */
export function isFollowUp(heading: string | null): boolean {
  return heading !== null && heading.toLowerCase().startsWith("follow-up");
}
