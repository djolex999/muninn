# Meeting summary length and structure: what research says makes a summary useful

Scope: datasets (AMI, ICSI, QMSum, MeetingBank, ELITR, MediaSum), LLM-era failure modes, HCI/user studies, and length scaling. Context: Muninn currently writes a 3-5 sentence summary for 2-60 min Serbian/English calls.

## 1. Datasets: reference summary lengths, compression, abstractive vs extractive, topic/query-focused

### Takeaway
Reference summaries in meeting datasets are very short relative to transcripts (QMSum about 0.6% of source words; MeetingBank segments about 3%; AMI/ICSI generic abstracts about 300-490 words for 6k-13k-word meetings). Recent work argues these references are too compressed to be a good target, and that a useful summary for a long meeting is several times longer. Users strongly prefer abstractive over extractive summaries.

### Cited Findings
- QMSum (Zhong et al., NAACL 2021): 232 meetings (137 AMI product, 59 ICSI academic, 36 Welsh/Canadian parliament committee), 1,808 query-summary pairs. Average meeting length 9,069.8 words, average query-based summary 69.6 words, 7.8 queries per meeting, 9.2 speakers. — [QMSum, ar5iv](https://ar5iv.labs.arxiv.org/html/2104.05938); [ACL Anthology](https://aclanthology.org/2021.naacl-main.472)
- Same table gives generic (whole-meeting) abstract lengths: AMI meetings average 6,007.7 words with 296.6-word summaries; ICSI meetings 13,317.3 words with 488.5-word summaries (units not stated in the paper; presumably words). — [QMSum Table 1](https://ar5iv.labs.arxiv.org/html/2104.05938)
- QMSum annotation design: annotators first segmented each meeting into 3-8 main topics (noun phrases with turn spans), then wrote 1-2 general queries per meeting (answers about 50-150 words) and about 3 specific queries per main topic (answers about 20-100 words). Summaries had to be faithful, abstractive, concise, past tense, and refer to speakers by role, not pronouns. — [QMSum](https://ar5iv.labs.arxiv.org/html/2104.05938)
- QMSum query-type mix (100 sampled test queries): multi-person interaction 40, personal opinion 22, conclusion/decision 19, overall content 12, reason 7; "reason" (why) queries were hardest to locate and organize. — [QMSum Table 5](https://ar5iv.labs.arxiv.org/html/2104.05938)
- QMSum extract-then-summarize: a hierarchical ranking "Locator" that keeps 1/6 of the transcript recovers 72.5% (ROUGE-L recall) of gold relevant spans, and summarizers fed Locator output score close to those fed gold spans. The paper also reports 74% of sampled model summaries had factual inconsistencies and 31% were unrelated to the query (pre-LLM models). — [QMSum](https://ar5iv.labs.arxiv.org/html/2104.05938)
- QMSum test split: documents average 10.4K words (min 2.3K, max 23.9K); reference summaries average 3.4 sentences / 64.7 words (min 14, max 188) = 0.62% of source length. Qwen2.5-7B zero-shot outputs average 162.9 words (1.56%), Qwen2.5-72B 238.8 words (2.29%), and the authors' segment-level method S3 486.9 words / 23.3 sentences (4.66%). The authors call 0.62% an "extreme compression ratio" that "likely limits content coverage", and say even the 2.29% baseline seems "insufficient to capture the full scope of long meeting discussions". — [Ryu et al., "Segment-level Tree Search for Long Meeting Document Summarization", arXiv 2606.08445, 2026 (preprint)](https://arxiv.org/abs/2606.08445)
- Same paper: for inputs over 10K tokens a zero-shot LLM produces summaries under 1% of source length and its relevance score degrades as input grows; segment-wise summarization followed by composition and refinement stays stable. Intro: "overly short summaries are often insufficient". — [arXiv 2606.08445](https://arxiv.org/abs/2606.08445)
- MeetingBank (Hu et al., ACL 2023): 1,366 city council meetings, 3,579 hours, 6 US cities, 6,892 segment-level instances. Average meeting 2.6 hours and 28,358 tokens; average segment 2,892 transcript tokens and 87 summary tokens; reported compression rate 97% (i.e., summary about 3% of segment). — [MeetingBank paper](https://aclanthology.org/2023.acl-long.906); [dataset page](https://meetingbank.github.io/dataset)
- ELITR Minuting Corpus (LREC 2022): 120 English and 59 Czech meetings, about 180 hours; many meetings have 2 or more independently written minutes (up to 11), showing that different minute-takers produce different minutes for the same meeting. The AutoMin 2025 findings note an average one-hour meeting yields about 20,000 tokens. Per-meeting minutes length not found in the material I could read. — [ELITR corpus](https://aclanthology.org/2022.lrec-1.340); [AutoMin 2025 findings](https://arxiv.org/html/2509.13814v1)
- MediaSum (Zhu et al., NAACL 2021): 463.6K NPR/CNN interview transcripts; dialogues average 1,553.7 words, summaries 14.4 words (NPR 906.3 / 40.2; CNN 1,630.9 / 11.3). These are topic blurbs, not meeting notes. — [MediaSum](https://arxiv.org/abs/2103.06410)
- AMI corpus: about 100 hours; 137 scenario meetings of 15-45 minutes each (about 65 hours), four participants, with both extractive and abstractive summary annotations. — [AMI corpus README](https://huggingface.co/datasets/leoapolonio/AMI_Meeting_Corpus/blob/main/README.md); [JEP-TALN 2024 paper](https://aclanthology.org/2024.jeptalnrecital-taln.35.pdf)
- Abstractive vs extractive, user study (Murray, Carenini, Ng, INLG 2010): 19 participants browsed AMI meetings under a 15-minute limit with one of three summaries, each 190-350 words (length matched to the human abstract). "Summary was useful" averaged 2.37/5 for human extracts, 3.21 for automatic abstracts, 4.63 for human abstracts. Users called extracts "not a summary"; the most common complaint about both automatic and human abstracts was being "too vague" ("[want] specific details"). Linking summary sentences to transcript spots was praised. — [Murray et al. 2010, W10-4211](https://aclanthology.org/W10-4211.pdf)
- Earlier decision-audit evaluation (Murray et al., ACM TSLP 2009): users reviewing AMI meetings to find how a decision was reached; human abstracts were the strongest aid; the task requires understanding "the evolution of the meeting participants' thinking", i.e. reasons, not just outcomes. — [Murray et al. 2009](https://www.cstr.ed.ac.uk/downloads/publications/2009/murray-acm09.pdf)

### Inferences
- Words per meeting minute (my arithmetic, not from a paper): AMI meetings run 15-45 min, so 296.6-word abstracts are roughly 7-20 words per minute. MeetingBank segments: 87 summary tokens per 2,892 tokens; at about 180 transcript tokens per minute (28,358 tokens / about 157 min) that is about 5-6 summary tokens per meeting minute.
- Muninn today: 3-5 sentences is about 60-100 words. A 60-minute call is about 9-12K words (AutoMin's 20K tokens/hour), so 3-5 sentences is about 0.6-1% of source, the same as QMSum references that 2026 work calls too compressed for long meetings. For a 5-minute call it is about 7-10%, which is fine.
- Topic segmentation is the common structure in human annotation (QMSum's 3-8 topics; Asthana et al.'s chapters, below), so per-topic summaries are well supported.

### Gaps
- Exact per-meeting minutes length for ELITR/AutoMin: not found (table not readable in the material I fetched).
- No dataset reports summary length as a function of meeting duration (words per minute) directly; the numbers above are my derivation.
- No Serbian meeting-summarization dataset found (not searched in depth).

## 2. LLM-era failure modes and what improves them (2023-2026)

### Takeaway
Omission (missing info, especially specifics) is by far the most common error in LLM meeting summaries (about 97% of GPT-3.5 summaries in one study), followed by structural disorganization; hallucination and wrong-speaker attribution are rarer but real. Fact-first, multi-stage pipelines (extract facts, label them as decision/action/insight, organize, then write) and segment-wise summarization reduce omission and hallucination substantially.

### Cited Findings
- Kirstein et al., "What's under the hood" (arXiv 2404.11124, 2024): annotated 35 QMSum summaries per model. Missing information appeared in 97% of GPT-3.5 and Zephyr summaries (89-97% across all 5 models). Structural disorganization 63% for GPT-3.5/Zephyr; incoherence 26-31%; hallucination 14% (GPT-3.5) and 23% (Zephyr); wrong references (misattributed speaker) 9%; incorrect reasoning 3%; redundancy 20%. Older encoder-decoder models were worse on most types (Pegasus-X: wrong references 40%, hallucination 37%). — [arXiv 2404.11124](https://arxiv.org/html/2404.11124v2)
- Same paper: automatic metrics track these errors poorly; about a third of metric-error pairs ignore or even reward the error (BLEU and QuestEval correlate positively with hallucination). — [arXiv 2404.11124](https://arxiv.org/html/2404.11124v2)
- Kirstein et al., "What's Wrong? Refining Meeting Summaries with LLM Feedback" (arXiv 2407.11919, 2024; QMSum Mistake dataset): 169 of 200 generated summaries (85%) had at least one of nine error types (redundancy, incoherence, language, partial omission, total omission, coreference/misattribution, hallucination, structure, irrelevance). Partial omission is defined as a topic mentioned "but not detailed"; their example is a summary that drops a specific percentage increase and its target. GPT-4 detected errors with about 89% accuracy overall but only 72% for hallucination and 81% for irrelevance. — [arXiv 2407.11919](https://arxiv.org/html/2407.11919v1)
- Same paper: a feedback-then-refine step with the transcript raised original summaries (overall rank 6.75; Likert relevance 2.28, informativeness 2.15) to rank 3.75 (relevance 3.10, informativeness 3.14), slightly above gold references (3.08 / 3.05). Feedback without the transcript barely helped; repeated refinement rounds eventually degraded summaries (more repetition and hallucination). — [arXiv 2407.11919](https://arxiv.org/html/2407.11919v1)
- Kirstein et al., "Re-FRAME the Meeting Summarization SCOPE" (Findings of EMNLP 2025): FRAME pipeline = (1) extract self-contained facts and verify them against the transcript, (2) label each as Decision / Action Item / Insight / Context and score relevance 1-10 (about 40% of facts kept), (3) build an outline where facts scored 8+ and all Decisions become main points, ordered thematically, not chronologically, (4) write and run one review pass. Median MESA error scores (lower is better) on QMSum: hallucination 3 (GPT-4o) to 1 (FRAME), omission 3 to 1; repetition 4 to 1. Target length 250 tokens, which held about 9 high-relevance facts plus 12 supporting facts. SCOPE adds nine reader-focused questions before content selection for personalization. — [arXiv 2509.15901](https://arxiv.org/html/2509.15901v2); [ACL Anthology](https://aclanthology.org/2025.findings-emnlp.1094/)
- Segment-then-compose: summarizing localized segments and then refining beats single-pass long-context summarization, even with long-context models; a 7B model with the method matched a 72B single-pass baseline. — [arXiv 2606.08445](https://arxiv.org/abs/2606.08445)
- Kirstein et al., "Is my Meeting Summary Good?" (MESA, arXiv 2411.18444, 2024): LLM evaluators can mask errors; human evaluation remains the gold standard; annotator agreement 0.832 (omission) and 0.820 (hallucination). — [arXiv 2411.18444](https://arxiv.org/html/2411.18444v1)
- Attribution errors in a production-like system: in Microsoft's recap study, 4 of 7 participants saw wrong pronouns for their names, more often for non-Western names. — [Asthana et al., arXiv 2307.15793](https://arxiv.org/html/2307.15793v3)

### Inferences
- A 3-5 sentence summary of a 60-minute call is structurally likely to commit "partial omission": it can name topics but not the numbers, dates and owners. The evidence points toward a short lead plus structured detail rather than simply more prose.
- For Serbian/English calls with Whisper transcripts, speaker misattribution and pronoun/gender errors (Serbian is gendered) are a likely risk; prefer names or roles over pronouns, as QMSum's annotation guide does.
- A single refine pass with the transcript in context helps; more rounds can hurt.

### Gaps
- No study found on LLM meeting summaries in Serbian or code-switched Serbian/English.
- No numbers found specifically on how often LLMs drop numbers/dates (only the qualitative partial-omission definition and example).

## 3. What readers want: user studies / HCI

### Takeaway
Readers want different things for different jobs: a quick list of decisions and action items for recall, and topic-organized detail with links back to the transcript for understanding or for absentees. A single fixed-length summary serves neither well. Specific details are the most-requested missing thing; vagueness is the most common complaint.

### Cited Findings
- Asthana, Hilleli, He, Halfaker (Microsoft; arXiv 2307.15793, listed as CSCW 2025): 7 information workers reviewed recaps of their own real meetings (mostly 60-minute). Two designs: "highlights" (key points and action items, 1-2 sentences each, with "show context") and "hierarchical" (topic chapters with a title, one-line summary, timespan, expandable notes, then raw transcript). Participants preferred highlights for quick overviews and sharing decisions, and the hierarchical view for understanding discussions; 6 of 7 valued the hierarchical overview, 4 found it slower than highlights for checking action items. Core claim: one summary can be "too verbose" for someone wanting highlights and "too concise" for someone needing context. — [arXiv 2307.15793](https://arxiv.org/html/2307.15793v3); [Microsoft Research](https://www.microsoft.com/en-us/research/?p=1144428)
- Same study: 6 of 7 found some highlights irrelevant to them and 4 wanted the most relevant items first; highlights lacked the discussion behind decisions ("It would have been nice to see notes around that"); 5 copied chapter text into email/chat; many wanted deep links to the transcript/video; one suggested grouping by attendee. Edits and additions were consistent relevance signals; deletions were not (done, redundant or inaccurate). "It's easier to fix or clarify these mistakes than to start from scratch." — [arXiv 2307.15793](https://arxiv.org/html/2307.15793v3)
- Murray et al. (INLG 2010): readers rated abstracts far more useful than extracts (4.63 / 3.21 vs 2.37 of 5); the shared complaint was vagueness and a wish for specific details; links from summary sentences to transcript lines were praised. — [W10-4211](https://aclanthology.org/W10-4211.pdf)
- Decision-audit work: understanding why a decision was made needs the reasoning trail, which bare decision lists omit. — [Murray et al. 2009](https://www.cstr.ed.ac.uk/downloads/publications/2009/murray-acm09.pdf); QMSum also found "reason" queries hardest. — [QMSum](https://ar5iv.labs.arxiv.org/html/2104.05938)
- Personalization: SCOPE's reader-focused questions improved knowledge fit and goal alignment over prompt-only baselines. — [arXiv 2509.15901](https://arxiv.org/html/2509.15901v2)
- Ryu et al. note summaries serve "both attendees and non-attendees" for understanding and recall. — [arXiv 2606.08445](https://arxiv.org/abs/2606.08445)

### Inferences
- For a single-user app where the user attended the call, the "highlights" use case (recall: decisions, actions, numbers) dominates; the "absentee" use case matters when notes are shared (PDF export).
- Bullets vs prose: the evidence supports scannable discrete items for decisions and actions (highlights) plus short topic-level prose, rather than either alone.

### Gaps
- No controlled study found comparing bullet vs prose meeting summaries directly; only practitioner opinion (e.g. a vendor blog recommending a hybrid), which I did not treat as evidence.
- No study found with explicit reader length preferences in words or sentences.
- Classic HCI work on meeting records (Whittaker et al.) was not retrievable in my searches.
- Sample sizes are small (7 in Asthana et al., 19 in Murray et al.).

## 4. How summary length should scale with meeting duration

### Takeaway
No controlled study sets a rule. Dataset references and LLM default outputs shrink as a share of the transcript as meetings get longer, and the most recent work argues this under-covers long meetings. The best-supported practice is scaling length with transcript length or topic count (for example per topic, as QMSum and recap chapters do) rather than a fixed sentence count.

### Cited Findings
- QMSum references: 0.62% of source; LLM baselines 1.56-2.29%; the authors' better-covering method 4.66%; zero-shot LLMs fall under 1% for inputs over 10K tokens. — [arXiv 2606.08445](https://arxiv.org/abs/2606.08445)
- MeetingBank: about 3% per segment (87 / 2,892 tokens). — [MeetingBank](https://aclanthology.org/2023.acl-long.906)
- Human abstracts in a user study ran 190-350 words per AMI meeting (15-45 min). — [W10-4211](https://aclanthology.org/W10-4211.pdf)
- FRAME targets 250 tokens (about 9 anchor facts plus 12 supporting) regardless of meeting. — [arXiv 2509.15901](https://arxiv.org/html/2509.15901v2)
- QMSum design: specific summaries about 20-100 words per topic, 2-4 topics per meeting, general summaries 50-150 words. — [QMSum](https://ar5iv.labs.arxiv.org/html/2104.05938)
- Practitioner (vendor blog, not a study): AssemblyAI's prompt asks for "a few sentences for a short call, a short paragraph for a long one", ordered topics, then decisions, then action items. — [AssemblyAI blog](https://www.assemblyai.com/blog/best-llm-for-summarizing-transcripts)

### Inferences
- A workable heuristic from these numbers (mine, not from a paper): a 2-3 sentence lead for any length, plus about one short item per topic (QMSum: 20-100 words per topic) and a full list of decisions/actions with numbers, dates and owners. That lands around 60-120 words for a 5-10 min call and 250-500 words for a 60-min call (about 2-4% of transcript), within the range the 2026 paper and the INLG 2010 human abstracts suggest.
- Scale by content (topics, decisions, numbers) rather than by minutes, since a 30-minute chat may have one topic.

### Gaps
- No empirical study found that tests different length-scaling rules against reader outcomes.
