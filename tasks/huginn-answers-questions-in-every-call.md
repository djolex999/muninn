# Huginn answers their questions in every call (2026-12-15)

Before: with Auto on, Huginn answered a question from the other side as soon as it was asked only when the call title looked like an interview (M30). Other calls got the general look every 90 s.

Now: every call checks their new talk each tick. A question (`has_question`, one per 20 s, never twice for the same words) gets an answer from `huginn::live_question_answer` (`QUESTION_ANSWER_RULES`); no question falls through to the general look. Interviews keep their own rules and still send only their lines. The whole transcript is sent in other calls so Huginn can see if the user already answered (then he says NIŠTA). The Huginn window ticks every 5 s (was 15 s). The tick is cheap: Claude is called only on a question or a due general look.

Files: src-tauri/src/live/ask.rs, src-tauri/src/huginn.rs, src/huginn/HuginnChat.tsx.
Not checked live on a real call. A throttled question in a non-interview call is answered on a later tick (interviews drop it).
