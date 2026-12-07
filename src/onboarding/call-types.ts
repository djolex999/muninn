/** The answers to "Which calls do you take most?"; Rust validates the same list (`CALL_TYPES`). */
export type CallTypeValue = "deals" | "clients" | "team" | "engineering" | "interviews" | "other";

export interface CallTypeChoice {
  value: CallTypeValue;
  title: string;
  description: string;
}

export const MAX_CALL_TYPES = 3;

export const CALL_TYPES: readonly CallTypeChoice[] = [
  { value: "deals", title: "Deals and investing", description: "Pitches, diligence, portfolio check-ins." },
  { value: "clients", title: "Clients and sales", description: "Discovery calls, demos, follow-ups." },
  { value: "team", title: "Team and management", description: "1:1s, planning, reviews." },
  { value: "engineering", title: "Product and engineering", description: "Standups, design reviews, incidents." },
  { value: "interviews", title: "Interviews and research", description: "Hiring, user research, expert calls." },
  { value: "other", title: "Something else, or a mix", description: "General notes for any call." },
];
