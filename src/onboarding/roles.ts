export type RoleValue = "investor" | "engineer" | "manager" | "other";

export interface RoleChoice {
  value: RoleValue;
  title: string;
  description: string;
}

export const ROLES: readonly RoleChoice[] = [
  {
    value: "investor",
    title: "Investor",
    description: "Pitches, diligence and portfolio calls, with the decisions kept.",
  },
  {
    value: "engineer",
    title: "Engineer",
    description: "Technical calls, design reviews and incident follow-ups.",
  },
  {
    value: "manager",
    title: "Manager",
    description: "One-on-ones, team meetings and the actions that follow.",
  },
  {
    value: "other",
    title: "Other",
    description: "Something else. Muninn still records, transcribes and writes the note.",
  },
];
