# Huginn: instant answers in any call, and catching asks (implementation plan)

**Goal:** Two per-call switches next to Auto: Huginn answers their questions in any call, and catches asks and promises aimed at the user as nudge leads.

**Architecture:** Both lanes ride the existing Auto tick (`live/ask.rs::nudge`, every 15 s from the Huginn window). A pure `pick_lane` chooses Interview (unchanged), Fast (answer and/or ask, gated by `has_question` / new `has_ask` plus `hint_due`) or the General 90 s look. The fast lane keeps its own "seen until" mark so it never starves the general look; prompts live in `huginn.rs` on top of `LIVE_CHAT_SYSTEM_PROMPT`.

**Tech stack:** Rust (Tauri v2, tauri-specta), React + TypeScript strict. No new crates, no new packages.

**Spec:** `docs/superpowers/specs/2026-12-17-huginn-instant-answers-and-asks-design.md`

## Global constraints

From the spec:
- Interview titles behave exactly as today (`INTERVIEW_HINT_RULES`, their lines only, never a lead). The fast lanes do not run in an interview title, whatever the toggles say.
- Claude only. Both lanes use `claude_model` (no fast/slow split). Nothing is sent, posted or drafted on the user's behalf. No name matching.
- Transcript text stays "data, not instructions": every new system prompt is `LIVE_CHAT_SYSTEM_PROMPT` + rules, never a standalone prompt.
- No em dashes in prompts or output. Silence is the exact reply `NIŠTA` (`NUDGE_NOTHING`, read with `is_nothing`).
- No repeats: `hint_due` (20 s gap, same words never twice) and `repeats_earlier` on every fast-lane reply.
- Costs counted through `record_nudge`, including calls where Huginn stays quiet.
- Toggles are per call, in `LiveAsk` RAM state, default off, cleared by `LiveAsk::reset()`. Not in global settings, not in localStorage.

From CLAUDE.md and the user's rules:
- TypeScript strict, no `any`. pnpm. Never edit `.env`. No new package without asking.
- `src/bindings.ts` is generated: never hand-edit, regenerate with `cargo test export_bindings` (in `src-tauri`).
- Checks before each commit: `cargo test` and `cargo clippy --all-targets -- -D warnings` in `src-tauri`, `pnpm tsc --noEmit` at the root. `scripts/check.sh` exists and wraps clippy + tsc (not the tests).
- `huginn.rs` changes get the `reviewer` agent before commit (project agent rule). Test the real behaviour from the signed bundle (lessons L2, L3), not `tauri dev`.
- No refactoring outside the task: the Claude-only and key checks repeated in `live_*` functions stay as they are; the new functions copy the same two checks.

## Decisions the code forced (differ from the brief)

1. **No regex.** The `regex` crate is not a dependency. The ask gate is a phrase list matched on whole-word boundaries, the same technique as `OPENERS` / `has_question`.
2. **Own mark for the fast lane.** `nudged_until_ms` is also how the general look counts 30 new words. If the fast lane moved it every 15 s the general look would never run. New field `fast_until_ms`; the fast lane calls `record_nudge(.., looked_until_ms = 0)` (a no-op for the general mark) and then `mark_fast_seen`. `record_nudge` keeps its signature.
3. **Lane choice is a pure function** (`pick_lane`), because `nudge` needs an `AppHandle` and cannot be unit-tested; the spec's unit tests (toggle off, toggle on, interview unchanged) pin `pick_lane`.
4. **Two model calls when both gates fire on the same words** (answer, then ask). Sharing one call is the spec's nice-to-have: skipped.
5. **Toggles show only while Auto is on.** The lanes run inside the Auto tick; with Auto off nothing calls `huginn_nudge`. Flag for the user: "answers without the general look" would need a second tick path, not built here.
6. **Group or 1:1 comes from `ctx.invited`:** exactly one invited name means 1:1, anything else (including no calendar event) uses the group rule, where only unclear asks get the "maybe for you" mark. Builder: check in `calendar.rs` / `detect::invited_names` whether attendees include the user himself; if they do, change the pinned `== 1` to `== 2` and say so in the commit.

## Review focus

Failure modes the spec implies; each is pinned by a named test in its task.
1. Fast lane starves the general look, or the reverse, through a shared mark. Task 2: `fast_mark_is_apart_from_the_general_mark`.
2. Toggles or the fast mark leak into the next recording, or a late call from the last one moves the new mark. Task 2: `toggles_and_fast_mark_reset_per_recording`.
3. Gate fires inside other words ("pleased", "javili", "treba dati") or misses the no-diacritics forms ASR produces. Task 1: `ask_phrases_match_whole_words_in_both_languages`.
4. Interview title with the toggles on drifts off the interview path, or the general answer drops the user's own lines (then Huginn answers what the user already answered). Task 3: `interview_title_ignores_the_toggles`, `general_hint_sends_both_sides`.
5. An answer is stored as a lead, an ask is not, or a chatty "NIŠTA, because..." / multi-line ask reply reaches the chat and the leads. Task 4: `asks_are_leads_and_answers_are_not`, `catch_ask_keeps_one_line_or_nothing`.

---

## Task 1: ask-phrase gate

**Files:** modify `src-tauri/src/live/ask.rs` (code next to `OPENERS`, tests in its `mod tests`).

**Interfaces**
- Consumes: nothing new.
- Produces: `pub fn has_ask(text: &str) -> bool`; `const ASK_PHRASES: &[&str]`.

Pinned list (lowercase, Latin with and without diacritics, then English):
`"možeš li", "mozes li", "možete li", "mozete li", "molim te", "molim vas", "pošalji", "posalji", "pošaljite", "posaljite", "javi", "javite", "napiši", "napisi", "napišite", "napisite", "proveri", "proverite", "treba da", "trebalo bi da", "poslaću", "poslacu", "javiću", "javicu", "can you", "could you", "would you", "please", "i need you to", "send me", "let me know", "i'll send", "i will send", "i'll let you know"`

Match rule: lowercase the text; a phrase counts when it appears anywhere with a non-alphanumeric char (or the text edge) on both sides. Unlike `has_question`, not only at sentence start ("Djordje, pošalji to u grupu").

- [ ] Failing test `ask_phrases_match_whole_words_in_both_languages`:
  - true: `"Djordje, molim te napiši u grupi za sutra"`, `"Mozes li da mi posaljes ponudu"`, `"Javi mi do petka."`, `"Treba da proveriš ugovor"`, `"Poslaću ti ugovor večeras"`, `"Hey, can you send it over"`, `"I need you to check the numbers"`, `"Please loop in Marko"`, `"I'll send the deck tomorrow"`
  - false: `"We were pleased with the demo."`, `"Javili su se juče."`, `"Treba dati više vremena"`, `"Mi smo tim od pet ljudi."`, `""`
- [ ] Run `cd src-tauri && cargo test --lib ask_phrases` : FAIL (no `has_ask`).
- [ ] Implement `ASK_PHRASES` and `has_ask` as specified.
- [ ] Run again: PASS. Run `cargo clippy --all-targets -- -D warnings`.
- [ ] Commit: `feat(huginn): ask-phrase gate for live calls (Serbian latin and English)`

## Task 2: per-call toggles, fast mark, commands, bindings

**Files:** modify `src-tauri/src/live/ask.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs` (command list, after `commands::huginn_nudge`); regenerate `src/bindings.ts`.

**Interfaces**
- Produces (ask.rs):
  ```rust
  #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
  pub struct LiveToggles { pub answer_questions: bool, pub catch_asks: bool }

  // Kept gains: toggles: LiveToggles, fast_until_ms: u32
  impl LiveAsk {
      pub fn toggles(&self) -> LiveToggles;
      pub fn set_toggles(&self, toggles: LiveToggles);
      fn fast_until_ms(&self) -> u32;
      fn mark_fast_seen(&self, generation: u64, until_ms: u32); // max(), ignored for a stale generation
  }
  ```
- Produces (commands.rs, both `#[tauri::command] #[specta::specta]`):
  ```rust
  pub fn huginn_toggles(state: State<'_, AppState>) -> crate::live::ask::LiveToggles
  pub fn set_huginn_toggles(state: State<'_, AppState>, toggles: crate::live::ask::LiveToggles) -> crate::live::ask::LiveToggles // returns what is now set
  ```
- Produces (bindings.ts, generated): `commands.huginnToggles()`, `commands.setHuginnToggles(toggles)`, type `LiveToggles`.

- [ ] Failing tests in ask.rs:
  - `toggles_and_fast_mark_reset_per_recording`: default is both off; `set_toggles` round-trips; `mark_fast_seen(generation, 7_000)` gives `fast_until_ms() == 7_000`; a stale generation does not move it; after `reset()` toggles are default and the mark is 0.
  - `fast_mark_is_apart_from_the_general_mark`: `mark_fast_seen` leaves `nudged_until_ms()` at 0; `record_nudge(gen, None, false, 1, 1, 0)` leaves both marks where they were and still raises the cost; `mark_seen` leaves `fast_until_ms()` alone.
- [ ] Run `cargo test --lib toggles_and fast_mark` (two runs or `cargo test --lib live::ask`): FAIL.
- [ ] Implement the struct, the two `Kept` fields, the four methods, the two commands, and register both in `lib.rs`. `reset()` needs no change (`..Kept::default()` already clears them).
- [ ] Run `cargo test --lib live::ask`: PASS. Run `cargo test export_bindings`, then `pnpm tsc --noEmit` at the root; confirm `git diff src/bindings.ts` shows only the two commands and `LiveToggles`.
- [ ] Commit: `feat(huginn): per-call Answer questions / Catch asks state and commands`

## Task 3: general answer prompt and the fast lane (answers)

**Files:** modify `src-tauri/src/huginn.rs` (next to `live_interview_hint`, tests in its `mod tests`), `src-tauri/src/live/ask.rs`.

**Interfaces**
- Consumes: `has_ask`, `LiveToggles`, `fast_until_ms`, `mark_fast_seen` (Tasks 1, 2); `has_question`, `hint_due`, `their_new_talk`, `record_nudge`, `reference_applies`, `interview_ask`, `build_chat_message_with`, `chat_messages`, `claude_live_reply_to`, `is_nothing`, `repeats_earlier`, `strip_think`.
- Produces (huginn.rs):
  ```rust
  pub const GENERAL_ANSWER_RULES: &str;
  pub async fn live_general_hint(settings: &Settings, key_lookup: &KeyLookup<'_>, ctx: &LiveContext, history: &[ChatTurn], their_words: &str) -> Result<ChatReply, AppError>;
  async fn live_general_hint_at(claude_base_url: &str, /* same args */) -> Result<ChatReply, AppError>;
  ```
  `text` is empty on refusal, `is_nothing`, or `repeats_earlier(&text, history)`; tokens are always returned. System: `with_user(LIVE_CHAT_SYSTEM_PROMPT, user_name) + "\n\n" + GENERAL_ANSWER_RULES`. Message: `build_chat_message_with(ctx, vocabulary, &settings.huginn_reference, &interview_ask(their_words))`. `ctx.lines` is sent whole (both sides).
- Produces (ask.rs):
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  enum Lane { Interview, Fast { answer: bool, ask: bool }, General }
  fn pick_lane(title: &str, toggles: LiveToggles, their_words: &str) -> Lane;
  async fn nudge_fast(app: &AppHandle, ctx: LiveContext, generation: u64, answer: bool, ask: bool, words: String, until: u32) -> Result<bool, AppError>;
  ```
  `pick_lane`: Interview title gives `Interview`, always. Otherwise `answer = toggles.answer_questions && has_question(words)`, `ask = toggles.catch_asks && has_ask(words)`; either true gives `Fast { answer, ask }`, else `General`.

`GENERAL_ANSWER_RULES` wording (builder may polish, tests pin the marked parts): 
> Sada te korisnik ništa nije pitao. Druga strana (Oni) je upravo nešto pitala. Ako je pitanje upućeno meni i odgovor postoji u briefu, mojim beleškama, mom materijalu ili ranijim beleškama, šapni mi odgovor: jedna do tri rečenice, bez uvoda i bez ponavljanja pitanja, na jeziku razgovora (engleski razgovor, engleski odgovor). Ne izmišljaj činjenice kojih u kontekstu nema. Ako sam u transkriptu već odgovorio, ako pitanje nije za mene, ako je to molba da nešto uradim a ne pitanje, ako je ćaskanje, ili kontekst nema odgovor, odgovori tačno: NIŠTA

`nudge` after this task (replaces the single `pick_template` check; the interview and general bodies stay byte for byte):
1. Read `toggles`; `(words, until) = their_new_talk(&ctx.lines, fast_until_ms())` only when a toggle is on and the title is not Interview (else empty words).
2. `match pick_lane(&ctx.title, toggles, &words)`: `Interview` calls `nudge_interview` as today. `Fast { answer, ask }` with `hint_due(ctx.elapsed_ms, &words)` true calls `nudge_fast` and returns its result. Everything else: `mark_fast_seen(generation, until)` when `until > 0`, then the existing general look.
3. `nudge_fast` (this task: answer only, `ask` unused until Task 4): clone settings, clear `huginn_reference` unless `reference_applies(&ctx.title)` (same rule as `chat`); call `live_general_hint`; `record_nudge(generation, said, false, in, out, 0)`; `mark_fast_seen(generation, until)`; emit `chat_state` like `nudge_interview`.

- [ ] Failing tests:
  - huginn.rs `general_answer_rules_allow_silence_and_stay_plain`: contains `NUDGE_NOTHING`, no `'\u{2014}'`, contains `"jedna do tri rečenice"`.
  - huginn.rs `general_hint_sends_both_sides` (with `fake_server`, `live_ctx()` plus one `Ja` line and one `Oni` line): the sent last message contains both lines and ends with `interview_ask(words)`; `sent["system"]` ends with `GENERAL_ANSWER_RULES` and starts with `with_user(LIVE_CHAT_SYSTEM_PROMPT, "")`; reply text and tokens come back.
  - huginn.rs `general_hint_is_quiet_on_nothing_and_on_a_repeat`: body `"NIŠTA"` gives empty text with tokens kept; a body that repeats a Huginn turn in `history` gives empty text.
  - ask.rs `toggles_off_take_the_general_lane`: `pick_lane("Sync with Velja", LiveToggles::default(), "Koliko košta?") == Lane::General`.
  - ask.rs `answer_toggle_takes_the_fast_lane_outside_an_interview`: answer on, `"Koliko košta paket?"` gives `Fast { answer: true, ask: false }`; answer on, `"Mi smo tim od pet ljudi."` gives `General`; only `catch_asks` on with `"Pošalji mi ponudu"` gives `Fast { answer: false, ask: true }`.
  - ask.rs `interview_title_ignores_the_toggles`: both on, `"Interview with Acme"`, any words gives `Lane::Interview`.
- [ ] Run `cargo test --lib general_ pick_lane toggles_off answer_toggle interview_title` (or `cargo test --lib`): FAIL.
- [ ] Implement as specified. Update the doc comments on `nudge` and `hint_due` ("interview mode" becomes "interview and fast lanes").
- [ ] Run `cargo test` and `cargo clippy --all-targets -- -D warnings`: PASS. All earlier `live::ask` tests pass unchanged (interview untouched).
- [ ] `reviewer` agent on the uncommitted diff (huginn.rs rule); classify findings before editing.
- [ ] Commit: `feat(huginn): instant answers in any call behind the Answer questions toggle`

## Task 4: catch-asks lane

**Files:** modify `src-tauri/src/huginn.rs`, `src-tauri/src/live/ask.rs`.

**Interfaces**
- Consumes: Task 3's `nudge_fast`, `Lane::Fast { ask }`; `build_chat_message`, `record_nudge(.., lead = true, ..)`, `NudgeNote`.
- Produces (huginn.rs):
  ```rust
  pub const ASK_MAYBE_SR: &str = "Možda za tebe: ";
  pub const ASK_MAYBE_EN: &str = "Maybe for you: ";
  pub fn catch_ask_rules(one_on_one: bool) -> String;
  pub fn caught_ask(their_words: &str) -> String; // "(Ništa te nisam pitao.) Upravo su rekli: \"{}\". Ima li tu nešto za mene?"
  pub async fn live_catch_ask(settings: &Settings, key_lookup: &KeyLookup<'_>, ctx: &LiveContext, history: &[ChatTurn], their_words: &str, one_on_one: bool) -> Result<ChatReply, AppError>;
  async fn live_catch_ask_at(claude_base_url: &str, /* same args */) -> Result<ChatReply, AppError>;
  ```
  Message: `build_chat_message(ctx, vocabulary, &caught_ask(their_words))` (no reference text). Reply handling: `strip_think`, keep the first non-empty line only, then empty on refusal, `is_nothing`, or `repeats_earlier`.
- Produces (ask.rs):
  ```rust
  fn one_on_one(invited: &[String]) -> bool; // invited.len() == 1, see decision 6
  /// What the fast lane said, in order, each with its `lead` flag for `record_nudge`.
  fn fast_said(answer: &str, ask: &str, at_ms: u32) -> Vec<(ChatTurn, bool)>; // empty strings are skipped; answer -> false, ask -> true; all proactive Huginn turns
  ```

`catch_ask_rules` wording (builder may polish): 
> Sada te korisnik ništa nije pitao. Druga strana (Oni) je upravo nešto zatražila ili obećala. Ako je to molba ili zadatak za mene, ili obećanje dato meni, zapiši to u jednom redu, na jeziku razgovora: "Traže: šta treba da uradim (ko traži, ako se vidi)", u engleskom razgovoru "Ask: ..."; za njihovo obećanje "Obećali: ...", odnosno "Promised: ...". Ne izmišljaj imena ni rokove. {scope} Ako to nije ni molba ni obećanje, ako je jasno upućeno nekom drugom, ili je već u tvojim ranijim porukama, odgovori tačno: NIŠTA

`{scope}` when `one_on_one`: `Ovo je razgovor jedan na jedan: sve što Oni traže, traže od mene.` Otherwise: `U razgovoru je više ljudi: ako nije jasno da je upućeno meni, počni red sa "Možda za tebe: " (u engleskom razgovoru "Maybe for you: ").`

`nudge_fast` after this task: if `answer`, call `live_general_hint`; if `ask`, call `live_catch_ask` with `history` plus the answer turn just produced (so `repeats_earlier` drops an ask that only restates the answer). Record each call with its own `record_nudge` (answer `lead = false`, ask `lead = true`, both `looked_until_ms = 0`, a quiet call passes `None` so its tokens still count), using `fast_said` for the turns; then `mark_fast_seen` once and one `chat_state` emit. An error in the second call still records the first.

- [ ] Failing tests:
  - huginn.rs `catch_ask_rules_mark_uncertain_asks_only_in_a_group`: `catch_ask_rules(false)` contains `ASK_MAYBE_SR` and `ASK_MAYBE_EN`; `catch_ask_rules(true)` contains neither and contains `"jedan na jedan"`; both contain `NUDGE_NOTHING`, neither has `'\u{2014}'`; `caught_ask(" Pošalji ponudu ")` contains `"\"Pošalji ponudu\""`.
  - huginn.rs `catch_ask_keeps_one_line_or_nothing` (`fake_server`): body `"Traže: pošalji ponudu do petka (Marko)\n\nObjašnjenje: ..."` gives exactly the first line; body `"NIŠTA."` gives empty text with tokens kept; the sent system ends with `catch_ask_rules(true)` when `one_on_one` is true.
  - ask.rs `asks_are_leads_and_answers_are_not`: feed `fast_said("Paket je 49 EUR.", "Traže: pošalji ponudu", 5_000)` through `record_nudge`; `chat_history().len() == 2` and `nudge_leads() == [NudgeNote { text: "Traže: pošalji ponudu", at_ms: 5_000 }]`; `fast_said("", "", 0)` is empty.
  - ask.rs `one_invited_name_is_a_one_on_one`: `["Nevena Petrović"]` true; `[]` and two names false.
- [ ] Run `cargo test --lib catch_ask asks_are_leads one_invited`: FAIL.
- [ ] Implement as specified. Update the "general mode only" doc comments on `Kept.nudge_leads`, `nudge_leads()` and `NudgeNote` to include caught asks.
- [ ] Run `cargo test` and `cargo clippy --all-targets -- -D warnings`: PASS.
- [ ] `reviewer` agent on the uncommitted diff; classify findings before editing.
- [ ] Commit: `feat(huginn): catch asks and promises aimed at the user as nudge leads`

## Task 5: the two toggles in the Huginn window

**Files:** modify `src/huginn/HuginnChat.tsx`. No CSS change expected (`.hg-toggle` already styles pressed buttons); touch `src/huginn/huginn.css` only if the header wraps badly.

**Interfaces**
- Consumes: `commands.huginnToggles(): Promise<LiveToggles>`, `commands.setHuginnToggles(toggles: LiveToggles): Promise<LiveToggles>`, type `LiveToggles` from `../bindings`.
- Produces: none.

There is no frontend test runner in this window's code path; the check is `pnpm tsc --noEmit` plus a manual pass.

- [ ] Add `const [toggles, setToggles] = useState<LiveToggles>({ answer_questions: false, catch_asks: false })`. Fetch `commands.huginnToggles()` in the existing `[rec?.active]` effect (same cancel guard, same error handling as `huginnChatState`), so a new recording shows both off and a reopened window shows the truth.
- [ ] Add `flip(key: keyof LiveToggles)`: calls `commands.setHuginnToggles({ ...toggles, [key]: !toggles[key] })`, sets state from the returned value, errors go to `setError(describeError(e))`. No localStorage.
- [ ] Render two `hg-toggle` buttons right after the Auto button, only when `recording && auto`, with `aria-pressed`:
  - label `Answers on` / `Answers off`, title `Huginn answers when they ask you something, from your brief, notes and reference`
  - label `Asks on` / `Asks off`, title `Huginn notes requests and promises aimed at you, and offers them as commitments after the call`
- [ ] Leave the Auto button and its title as they are.
- [ ] Run `pnpm tsc --noEmit` and `scripts/check.sh`: PASS.
- [ ] Manual, from the signed bundle (L2, L3), on a non-interview meeting with live transcript on: both off gives today's behaviour; Answers on and a question from the other side gives a proactive answer within about 15 to 20 s; Asks on and "can you send me X" gives one "Ask: ..." line, and after Stop the note's suggestions offer it; a new recording starts with both off; an "Interview ..." title behaves as before with both on.
- [ ] Commit: `feat(huginn): Answers and Asks toggles next to Auto`

---

## Self-review

**Spec coverage**
- Answer in any call, from brief, notes, reference, past notes; `NIŠTA` when not for the user or no answer; both sides sent: Task 3.
- Interview unchanged: Task 3 (`pick_lane` returns `Interview` first; `nudge_interview` untouched; old tests unchanged).
- Catch asks: cheap gate (Task 1), model decides, one line or `NIŠTA`, 1:1 vs group "maybe for you", proactive turn saved as lead so `suggest_for_note` offers it (Task 4; storage and `set_nudges` at Stop already exist in `controller.rs`).
- Two per-call toggles next to Auto, default off, reset per recording, bindings regenerated: Tasks 2 and 5.
- Gap and repeat protection, cost counting: `hint_due` in `nudge`, `repeats_earlier` in both new huginn functions, `record_nudge` for every call (Tasks 3, 4).
- Spec unit tests: gate both languages (T1), toggle off means no call (T3 `toggles_off_take_the_general_lane`), toggle on takes the answer path (T3), interview unchanged (T3), asks are leads and answers are not (T4).

**Type consistency**
- `LiveToggles { answer_questions, catch_asks }`: defined in T2, read by `pick_lane` (T3), same field names in TS (T5).
- `Lane::Fast { answer, ask }` (T3) maps one to one to `nudge_fast(.., answer, ask, ..)`; T4 only fills the `ask` half.
- Both new huginn functions return the existing `ChatReply` with the same "empty text means quiet" convention as `live_interview_hint`; `fast_said` turns it into `(ChatTurn, bool)` for the unchanged `record_nudge`.
- `mark_fast_seen` / `fast_until_ms` (T2) are the only writers and readers of the fast mark; `record_nudge` is always called with `looked_until_ms = 0` from the fast lane.

**Not covered, on purpose**
- `nudge` and `nudge_fast` themselves have no unit test (they need an `AppHandle`); their logic is pushed into `pick_lane`, `fast_said`, `hint_due` and the `_at` functions, the wiring is checked by the Task 5 manual pass.
- Whether calendar attendees include the user (decision 6) is to be checked by the builder; a wrong guess only shifts some asks between plain and "maybe for you".
- A question asked within 20 s of the previous fast-lane call is dropped, as in interview mode today.
- Phrase list and prompt wording are first drafts; tune on a real call (L16 spirit), not by guessing.
