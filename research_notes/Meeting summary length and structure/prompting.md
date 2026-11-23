# Prompting for summary length and density (Claude focus)

Context checked in code: the fixed system prompt in `src-tauri/src/huginn.rs` (lines ~25-40) says `## Sažetak` / `(3 do 5 rečenica)`; the same SYSTEM_PROMPT is sent to both Claude and Ollama (`claude_reply(..., SYSTEM_PROMPT, user_message)` and `ollama_reply(..., SYSTEM_PROMPT, user_message)`).

## Q1. How reliably do LLMs follow word vs sentence vs paragraph vs bullet targets?

### Takeaway
Structural units (sentences, bullets) are followed far more precisely than granular units (words, tokens, characters). Word targets are fine at about 50 to 100 words but drift a lot at 200 or more, usually by producing too little. For a meeting summary, ask for a sentence, bullet or paragraph count, not a word count.

### Cited Findings
- Llama-3-8B-Instruct, zero-shot summarization (YTSeg, CNN/DM): sentence-count exact match was 99.2% at 1 sentence, 98.6% at 3 and 84.6% at 8. Bullet-count exact match was 99.8% at 3 and 5, and 98.8% at 8 — [Retkowski & Waibel 2025, Zero-Shot Strategies for Length-Controllable Summarization](https://arxiv.org/html/2501.00233v2)
- Same paper, word targets: 79.7% length compliance at 50 words, but only 26.8% at 200 words. Tokens (0.8% at 50) and characters (7.0% at 150) are worst — [arXiv 2501.00233](https://arxiv.org/html/2501.00233v2)
- Same paper: "systematic bias towards under-generation" for targets above about 125 words. Some other models (Mistral-Nemo) overshoot short targets, at only 14.5% compliance at 50 words — [arXiv 2501.00233](https://arxiv.org/html/2501.00233v2)
- Same paper, fixes: automated revision (check the length, ask the model to revise, up to 5 rounds) raised compliance at 200 words from 27.5% to 92.8%. "Length approximation" and "target adjustment" are nearly free. Quality held: perplexity and ROUGE stayed stable — [arXiv 2501.00233](https://arxiv.org/html/2501.00233v2)
- LIFEBench (NeurIPS 2025 Datasets and Benchmarks track): 10,800 instances, 26 LLMs, length targets from 16 to 8,192 words. Most models follow short length instructions reasonably well but "deteriorate sharply beyond a certain threshold". They often under-generate, stop early or refuse. Reasoning models follow length best. The abstract gives no Claude-specific numbers, and I could not open the PDF (too large) — [arXiv 2505.16234](https://arxiv.org/abs/2505.16234v2)
- An exact-count study reports that gpt-4.1's compliance with exact word, sentence or token counts goes from under 30% with naive prompts to over 95% with a "countdown" prompting scheme — [arXiv 2508.13805](https://arxiv.org/pdf/2508.13805)
- Errors in a model's own length tracking grow with text length. The same pattern holds for word and sentence constraints — [Can LLMs Track Their Output Length?, arXiv 2601.01768](https://arxiv.org/html/2601.01768v2)
- Counting constraints (words, sentences) are followed less reliably than categorical ones (language, case). That paper also found every tested model biased toward writing more than 10 sentences — [Control Illusion, arXiv 2502.15851](https://arxiv.org/html/2502.15851v2)

### Inferences
- "3 to 5 sentences" is already the most reliable kind of constraint. For longer meetings, keep the same unit: either more sentences (for example 6 to 8) or a fixed number of short paragraphs, or "N bullets of one sentence each". Don't switch to words.
- Above about 8 sentences, exact-match accuracy starts to drop (84.6% at 8 for Llama-3-8B). A range ("6 to 8") is safer than an exact number. Ollama models will be noticeably less precise than Claude.
- If a hard guarantee is needed, the cheap fix that the research supports is to check the length in code (count sentences in `## Sažetak`) and re-prompt once when it misses. Arguably over-engineering for a single-user app.

### Gaps
- I found no published length-compliance numbers for current Claude models (Sonnet 5 / Opus 5.x). LIFEBench's per-model table was not readable here.
- I found no study that measures paragraph-count compliance on its own. The Retkowski paper covers paragraphs only as part of its "structural units" group.

## Q2. What Anthropic's official guidance says on this

### Takeaway
Officially, Anthropic says: be explicit about the output format and length, give the reason for it, phrase the rule as what to do rather than what not to do, use examples and XML tags, put the transcript first and the instructions last, and state scope explicitly because newer models take instructions literally. On conflicts, Anthropic says the **system prompt takes precedence over the user message**. That works directly against the plan to override "3 to 5 sentences" from the user turn.

### Cited Findings (official Anthropic docs)
- "Be specific about the output format and constraints you want." Also: "Think of Claude as a brilliant but new employee who lacks context on your norms" — [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- Give the reason behind an instruction: "Providing context or motivation behind your instructions... can give Claude more information about your goals". The example is the text-to-speech / ellipses rule, followed by "Claude can generalize from the explanation" — [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- "Tell Claude what to do instead of what not to do". For example, "Your response should be composed of smoothly flowing prose paragraphs" instead of "Do not use markdown". The page also recommends XML format indicators and matching the prompt's style to the output you want — [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- Examples: "one of the most reliable ways to steer Claude's output format, tone, and structure". Make them relevant and diverse, wrap them in `<example>` tags, and use 3 to 5 — [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- Long context (20k+ tokens): "Put long-form data at the top... above your query, instructions, and examples"; "Queries at the end can improve response quality by up to 30 percent in tests". Wrap documents in XML tags. "Ground responses in quotes": ask Claude to pull relevant quotes first, then do the task — [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- Sonnet 5 "calibrates response length to the complexity of the task", and "Positive examples showing how Claude can communicate with the appropriate level of concision tend to be more effective than negative examples or instructions that tell the model what not to do." Also: "interprets prompts literally... does not silently generalize an instruction from one item to another... state the scope explicitly" — [Prompting Claude Sonnet 5](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-sonnet-5)
- Opus 5: default responses "run longer than prior Opus models'", and the effort setting "does not reliably" shorten visible output, so "prompt for it explicitly". Written deliverables such as summaries are also longer. The suggested line is "Match the length of written documents to what the task needs: cover the substance, but do not pad with filler sections, redundant summaries, or boilerplate." In a long system prompt, add a short length reminder near the end — [Prompting Claude Opus 5](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-opus-5)
- Summarization guide: "There is no single correct summary for any given document. Without clear direction, it can be difficult for Claude to determine which details to include... identify the specific information you want to include". It also notes that Claude can be steered "to be more or less verbose... or provide a higher- or lower-level summary" — [Legal summarization use-case guide](https://platform.claude.com/docs/en/about-claude/use-case-guides/legal-summarization)
- **System vs user:** "When the two conflict, system instructions take precedence, so use the `system` role for operator-level facts and constraints that should hold even if the end user asks for something different." The same page also says "Claude does follow instructions that arrive in user turns." It advises: "Phrase the system content as context rather than as a command that overrides the user... language such as 'ignore what the user said' is less effective than stating what changed" — [Mid-conversation system messages](https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages.md)
- Mid-conversation `system` messages "take precedence over the top-level `system` field for the turns that follow them", but they are "not available on Claude Sonnet 5" — [Mid-conversation system messages](https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages.md)
- Independent research (not Anthropic): system/user separation "fails to establish a reliable instruction hierarchy". With conflicting constraints, claude-3-5-sonnet followed the system-side constraint only 29.9% of the time on average. On word-length conflicts it was "indecisive", reliably following neither side. Putting both constraints in one message with explicit priority framing raised Claude's obedience from 20.3% to 53.2% — [Control Illusion, arXiv 2502.15851](https://arxiv.org/html/2502.15851v2)

### Inferences
- A user-turn line such as "Sažetak: 8 do 10 rečenica" competes directly with the system's "(3 do 5 rečenica)". Officially the system wins. In practice the result is unpredictable, since the 2025 paper shows Claude is "indecisive" on length conflicts. Expect mixed outputs that land in between.
- Ways to reduce the conflict without editing the system prompt:
  - (a) Frame the user line as context plus a reason, as the docs advise: "Sastanak je trajao 92 minuta i pokrio 6 tema; da bi sažetak bio upotrebljiv bez transkripta, Sažetak ima 8 do 10 rečenica, po jednu do dve za svaku temu." The reason is what lets Claude reconcile it.
  - (b) Use a different unit that doesn't contradict the system: keep 3 to 5 sentences of overview, then add per-topic lines after them. But the system says "tačno ovim sekcijama", so an extra subsection may itself break the system rule.
  - (c) Put the length line at the very end of the user message, after the transcript.
- Flag: the cleanest and most reliable fix is a one-word change to the system prompt, for example "(3 do 5 rečenica, ili koliko poruka kaže)". The constraint "system prompt must stay unchanged" makes the override fragile by design. Worth re-checking whether that constraint is really hard.
- Ollama (local models) gets the same system prompt and follows instructions less precisely, so the override will be less reliable there.

### Gaps
- Anthropic does not document how Claude resolves a conflict between system and user formatting or length instructions beyond "system takes precedence". I found no official test numbers.
- The Control Illusion data is for Claude 3.5 Sonnet (2024). I found no equivalent measurement for Claude 4.x or 5.x.

## Q3. Techniques for specificity and grounding (avoiding generic fluff)

### Takeaway
Three things work, and they are well sourced: name the exact details you want (a details-to-extract list), ground the summary in quotes from the source, and fix the length while asking for more specific entities (Chain of Density). Human readers prefer a moderate density, about Chain of Density step 3, not the maximum.

### Cited Findings
- Chain of Density (Adams et al. 2023): GPT-4 writes a sparse summary, then over 5 rounds adds 1 to 3 "missing entities" per round while keeping the length fixed. It makes room by abstraction, fusion and compression. A missing entity must be relevant, specific (5 words or fewer), novel, faithful to the article and located anywhere in it — [arXiv 2309.04269](https://arxiv.org/html/2309.04269v1)
- Entity density (entities per token) for steps 1 to 5: 0.089, 0.129, 0.148, 0.158, 0.167. Human-written summaries: 0.151. Vanilla GPT-4: 0.122. The preferred density is about 0.15, around step 3. Of first-place votes, 61% went to steps 3 to 5, though annotator agreement was low (kappa 0.112). The vanilla baseline prompt asked for at most 70 words — [arXiv 2309.04269](https://arxiv.org/html/2309.04269v1)
- Chain of Density tradeoff: informativeness goes up with density while readability and coherence go down. Intermediate steps balance best — [arXiv 2309.04269](https://arxiv.org/html/2309.04269v1)
- Anthropic: specify the details to extract (their example names parties, dates and terms). Quote-grounding: "ask Claude to quote relevant parts of the documents first before carrying out its task" — [Legal summarization guide](https://platform.claude.com/docs/en/about-claude/use-case-guides/legal-summarization); [Prompting best practices](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)
- Anthropic: describe the target positively. Positive examples of the right concision beat "don't" lists — [Prompting Claude Sonnet 5](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-sonnet-5)

### Inferences
- For the Sažetak, a positive instruction in the spirit of Chain of Density beats a list of banned phrases. For example: "Svaka rečenica nosi bar jednu konkretnu činjenicu iz razgovora: ime, broj, iznos, datum, proizvod ili odluku." One short `<example>` of a dense sentence next to a vague one would steer harder than any rule.
- Running Chain of Density literally (5 rewrites) costs 5 times the output and is not needed. Its usable lesson is "fixed length + add specific entities + compress filler".
- A visible quotes-first step would pollute the Markdown note. Muninn already uses exact quotes for `{moment}` lines, so grounding exists in part. Asking for quotes inside a hidden tag and stripping them would be over-engineering here.

### Gaps
- I found no study measuring "concrete numbers/names" instructions on meeting transcripts specifically. The Chain of Density evidence is from news (CNN/DailyMail).
- The verbatim Chain of Density prompt is in the paper's Figure 2, an image I could not read. I did not reproduce its wording.

## Q4. Is scaling target length by transcript length or duration a known practice? Any ratios?

### Takeaway
Scaling by length is discussed in research (compression ratio as the control), but I found no established ratio for meetings and no official guidance from Anthropic. Zero-shot models largely ignore ratio instructions, so convert duration to a concrete sentence or bullet count in code.

### Cited Findings
- A student project (Stanford CS224N) proposes compression ratio (summary length / source length) as the control knob. GPT-4 "to a large degree, disregards the compression ratio hint in the prompt" — [Stanford CS224N report](https://web.stanford.edu/class/archive/cs/cs224n/cs224n.1244/final-projects/ZhengWang.pdf) (student project, low authority; the claim comes from the search snippet and I did not fetch the full report)
- An older extractive-era reference (Lin 1999, cited in a review) found the best automatic summaries at compression rates of about 15 to 30% of the source. That is not applicable to abstractive meeting notes, where 15% of a 1-hour transcript (~9k words) would be far too long — [Automatic Text Summarization Methods: A Comprehensive Review, arXiv 2204.01849](https://arxiv.org/pdf/2204.01849) (via search snippet)
- A 2025 paper argues summary quality should be judged relative to compression, because longer summaries inflate scores — [arXiv 2507.07653](https://arxiv.org/pdf/2507.07653) (search snippet only)
- Opus 5 guidance: "Match the length of written documents to what the task needs" — the only official nod toward scaling length to content — [Prompting Claude Opus 5](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/prompting-claude-opus-5)

### Inferences
- Practical approach: compute a bucket in Rust from duration or transcript word count, then pass a concrete range. For example, under 20 min: 3 to 5 sentences; 20 to 45 min: 5 to 7; 45 to 90 min: 7 to 10; over 90 min: 10 to 12, or 2 to 3 short paragraphs. These buckets are **my proposal, not a sourced ratio**. Calibrate them on 3 or 4 real meetings.
- Scaling by number of topics would track information content better than duration (a 90-minute meeting can have one topic), but it needs the model to count the topics. Simple version: "about one sentence per distinct topic, between X and Y".
- Keep the upper end at roughly 10 to 12 sentences. Past about 8, sentence-count precision drops (Q1), and long summaries lose the "read instead of the transcript" value.

### Gaps
- I found no source that gives a recommended summary length per minute of meeting, or per 1k transcript words, for LLM meeting notes.
- I did not check how commercial meeting-note tools (Granola, Otter, Fireflies) scale their summaries. That was out of scope.
