# Huginn: instant answers in any call, and catching asks

Status: draft for approval (2026-12-17). Size: a small change (two toggles on the existing live nudge loop).

## Why
Huginn answers a question the moment the other side asks it, but only in interview mode, which is picked by the note title (`pick_template(&ctx.title) == Interview` in `live/ask.rs::nudge`). The user loves that instant answer and wants it in any call. He also wants things said to him ("write in the group for X") caught at once, not only by the 90 s general look, and not by matching his name (ASR mangles names).

## Goals
- Any call can have Huginn answer questions instantly, from the brief, the user's notes, the pasted reference and past notes.
- Asks and promises aimed at the user are caught within seconds and end up where the after-call suggestions step already finds them.
- Both are switches in the Huginn window, next to Auto, per call, default off.

## Non-goals
- No fast/slow model split yet (both use `claude_model`). That comes with a later "read on the person" lane.
- No sending or posting anything on the user's behalf. No drafting the message yet.
- No name matching, no per-person profiles.

## Anti-goals
- Huginn must not talk over small talk or answer questions that were not for the user.
- Must not repeat himself (reuse `repeats_earlier`, `hint_due` gap and repeat check).
- Interview mode must behave exactly as today.

## Approaches considered
1. **Two toggles on the existing loop (chosen).** Answer questions and Catch asks are separate: answering costs a call per question, catching costs a call per request, and the user may want one without the other. Reuses the cheap gate, the in-flight guard, the cost counter and the nudge-leads storage.
2. One master toggle. Fewer controls, but you pay for both lanes whenever you want either.
3. Name-triggered capture. Rejected: unreliable under ASR, misses "can you send it" with no name.

## Design
**Answer questions (toggle).** In `nudge`, the interview branch runs when the interview template is picked OR the toggle is on. Interview titles keep `INTERVIEW_HINT_RULES` (candidate framing, their lines only). Other calls use a new general prompt: answer in one to three sentences from the brief, notes, reference and past notes; reply `NIŠTA` when the question is not for the user or the context has no answer. In the general case both sides' lines are sent, so Huginn sees when the user already answered. Gate: `has_question` on their new words, `hint_due` (20 s gap, no repeat).

**Catch asks (toggle).** A cheap regex gate on their new lines fires on request or promise phrasing, Serbian (latin, with and without diacritics) and English: "can you", "could you", "please", "I need you to", "možeš li", "pošalji", "javi", "treba da". Only then a model call decides whether it is for the user and returns one line ("Ask: write in the group for X (Marko)"), or `NIŠTA`. In a 1:1 every ask from Them is the user's; in a group call uncertain ones are marked "maybe for you". Output is a proactive Huginn turn, saved as a nudge lead (`NudgeNote`), so `suggest_for_note` offers it after the call and accepting it puts it in the commitments index. Same repeat and gap protections as answers.

**Settings/UI.** Two booleans per call held in live state (not global settings), exposed beside Auto in `HuginnChat.tsx`; bindings regenerated. Reset per recording like the rest of `live_ask`.

## Constraints
Claude only (like all live Huginn). Untrusted transcript text stays "data, not instructions" in every prompt. No em dashes in output. Costs are counted through `record_nudge`.

## Left to the builder
Exact regex lists and their tests; the general-prompt wording (mirror the tone of `LIVE_CHAT_SYSTEM_PROMPT`); where the toggles sit in the window; whether both lanes can share one model call when both fire on the same words (nice to have, not required).

## Tests
Unit: ask-phrase gate (positive and negative, both languages), toggle off means no call, toggle on in a non-interview title takes the answer path, interview title unchanged, asks are saved as leads and answers are not.
