# How leading AI meeting-note products size and structure their meeting summaries

Research date: 2026-11-23. 16 search/fetch calls. Most sources are vendor help centers (primary). Several sources were read only as search-result snippets and are marked "(snippet)". No product publishes a word or sentence count for its default summary. That number was not found for any product.

## Q1. What does each product's default summary look like?

### Takeaway
Every product in the set produces a **multi-section note**, not a single paragraph. The common shape is: a short overview/recap (one paragraph or a few bullets), then **topic-grouped sections with headings and bullets** (often linked to timestamps or chapters), then **action items / next steps**. A **decisions** section is increasingly standard (Google added one in April 2026; Read, Fathom, Krisp, Notion list decisions). None of them uses a fixed 3-5 sentence summary as the whole note. The short overview is only the top layer.

### Cited Findings

**Fireflies.ai** (default template "General Summary")
- Five default sections: "Meeting Keywords", "Meeting Overview" (high-level purpose), "Meeting Notes" (discussion as structured bullet points), "Time-stamped Notes" (notes grouped into timestamped chapters linked to the transcript), "Action Items" (tasks assigned to speakers) — [Fireflies guide](https://guide.fireflies.ai/articles/9547055509-learn-about-the-fireflies-ai-meeting-summaries)
- Built-in templates include General Summary, 1:1, Team Meeting (e.g. "Progress Review", "Challenges", "Upcoming Milestones"), Standup, BANT, Sales Call; custom templates supported — [Fireflies guide](https://guide.fireflies.ai/articles/9547055509-learn-about-the-fireflies-ai-meeting-summaries)

**Otter.ai**
- The Summary tab holds a concise AI summary ("Overview"), AI-generated action items (each linked to its source in the transcript), and an "Outline" of the main points. Clicking an outline item jumps to the transcript. The outline is generated live during recording — [Otter help: Conversation Page Overview](https://help.otter.ai/hc/en-us/articles/5093228433687-Conversation-Page-Overview); [Otter help: Meeting Summary Overview](https://help.otter.ai/hc/en-us/articles/9156381229079-Meeting-Summary-Overview) (snippet)
- Custom meeting templates toggle the sections Overview, Action Items, Insights, Outline — [Otter help: Custom Meeting Type Templates](https://help.otter.ai/hc/en-us/articles/31402572907415-Custom-Meeting-Type-Templates) (snippet)
- Summary email is sent within 2 hours, but not to guests if there are no action items and the conversation is 500 words or fewer — [Otter help: Meeting Summary Overview](https://help.otter.ai/hc/en-us/articles/9156381229079-Meeting-Summary-Overview) (snippet; the article was ~451 days old, so 2025)

**Granola**
- Default summarisation "adapts to most meetings". The docs do not publish a fixed default section list — [Granola docs: templates](https://docs.granola.ai/help-center/taking-notes/customise-notes-with-templates)
- Output is driven by the user's own jotted notes: headings and bullets the user types shape the final notes. A markdown heading makes the AI fill in bullets on that topic. Granola's own guide: if you write nothing, you get a generic summary — [Granola docs: taking notes](https://docs.granola.ai/help-center/taking-notes/taking-notes-in-granola); [Granola blog](https://www.granola.ai/blog/how-to-use-ai-to-take-meeting-notes-a-step-by-step-guide-for-2026) (snippets)
- Built-in templates for 1:1s, interviews, sales pitches, etc. Custom templates define sections such as "Key discussion points", "Decisions made", "Action items" — [Granola docs: templates](https://docs.granola.ai/help-center/taking-notes/customise-notes-with-templates)

**Fathom**
- The template-based summary has "clearly defined sections, including topics discussed, key takeaways, and next steps". Items are clickable to jump into the recording. Each recording also lists tasks, suggestions and decisions — [Zapier: Fathom features](https://zapier.com/blog/fathom-features/)
- 12 summary templates (including a chronological one and a sales-call one) — [Fathom help: Advanced AI Features](https://help.fathom.video/en/articles/640768) (snippet); [Zapier](https://zapier.com/blog/fathom-features/)

**tl;dv**
- "Smart Topics": automatically detects topics and gives each a short summary plus timestamped notes linked to the moment it was discussed. Built-in and custom note templates. Multi-meeting (weekly) summaries — [tl;dv help: AI meeting notes](https://intercom.help/tldv/en/articles/7198123-ai-meeting-notes) (snippet); [Zapier: tl;dv features](https://zapier.com/blog/tldv-features/) (snippet)

**Zoom AI Companion (meeting summary)**
- The host email contains "Quick Recap", "Summary" and "Next Steps" sections — [CU Boulder OIT](https://oit.colorado.edu/node/31001/) (snippet)
- The summary can be divided into distinct sections by topic, "depending on length" — [UNLV IT KB](https://help.unlv.edu/TDClient/33/IT-Support-Portal/KB/Article/2120/AI-Companion-Meeting-Summary) (snippet; the page itself blocked fetching)
- 9-10 pre-built summary templates (e.g. brainstorming, lecture summary, discussion). Hosts can set a default template per account or choose one per meeting — [Zoom Community: pre-built templates](https://community.zoom.com/t5/Zoom-AI-Companion/Level-up-your-AI-Companion-Meeting-Summaries-with-Zoom-s-Pre/m-p/243879); [Zoom Community: new templates](https://community.zoom.com/t5/Customer-Success-Forum/Streamline-Your-Meetings-with-the-New-AI-Companion-Summary/m-p/234354) (snippets)

**Microsoft Teams (Copilot / Intelligent Recap)**
- Recap has "AI notes" plus suggested follow-up tasks. "Chapters and topics" split the meeting into sections, using transcript keywords and shared PowerPoint Live content. AI notes need a supported-language transcript and a meeting of at least 5 minutes — [Microsoft Support: Meeting recap in Teams](https://support.microsoft.com/office/meeting-recap-in-microsoft-teams-c2e3a0fe-504f-4b2c-bf85-504938f110ef) (snippet)
- Without recording, the recap lacks speakers, topics and chapters — [Microsoft Learn: intelligent recap](https://learn.microsoft.com/en-us/microsoftteams/intelligent-recap-calls-meetings) (snippet)

**Google Meet "Take notes for me" (Gemini)**
- Notes are a Google Doc with sections Summary, Next steps, Details ("more detail on discussion points") — [Google Meet help](https://support.google.com/meet/answer/14754931?hl=en)
- April 30, 2026: a new "Decisions" section (each decision tagged Aligned / Needs further discussion / Disagreed / Shelved), per-meeting toggles for Summary, Decisions, Next steps and Details, and an "improved Summary: shorter and easier to scan" — [Workspace Updates, 2026-04](https://workspaceupdates.googleblog.com/2026/04/new-ways-to-customize-ai-generated-meeting-notes.html)
- Feb 2025: suggested next steps with assignees — [Workspace Updates, 2025-02](https://workspaceupdates.googleblog.com/2025/02/google-meet-take-notes-for-me-next-steps.html) (snippet)

**Read.ai**
- Meeting report = summary + **chapter summaries** + topics + action items (tagged to owners) + key questions, plus metrics and the transcript. Google Docs export: "AI-generated summary with chapters & topics breakdown, action items, key questions, full transcript" — [Read support: MCP Server](https://support.read.ai/hc/en-us/articles/49381158409491-MCP-Server); [Read support: Google Docs](https://support.read.ai/hc/en-us/articles/48660402148627-Saving-Meeting-Notes-to-Google-Docs) (snippets)

**Krisp AI notes**
- Vendor pages describe notes as agenda, key points and actions, with decisions, action items (auto-assigned) and topics — [Krisp: AI meeting summary](https://krisp.ai/ai-meeting-summary/); [Krisp blog](https://krisp.ai/blog/meeting-summary/) (marketing snippets; no help-center documentation found)

**Notion AI Meeting Notes**
- Summary formats: "Auto", Sales Call, Standup, Team Meeting, plus custom instructions. A reviewer describes the output as a structured summary with headings and numbered citations back to the transcript. Decisions and action items are saved on the page — [Notion product page](https://www.notion.com/product/ai-meeting-notes); [tl;dv review of Notion AI notes](https://tldv.io/ko/blog/notion-ai-meeting-notes-review/) (snippets)

### Inferences
- The industry default is a **layered note**: a 1-paragraph or few-bullet overview at the top, topic/chapter sections below, then actions (and more and more often decisions). A 3-5 sentence summary matches only the top layer ("Overview", "Quick recap", "Summary").
- Timestamped topics or chapters (Fireflies, Otter outline, tl;dv, Teams, Read, Fathom click-to-jump) are the main way products give depth without lengthening the overview.

### Gaps
- Granola's exact default section names: not documented publicly (the docs say only "adapts").
- Krisp: no help-center documentation found, only marketing pages.
- Which Google sections are on by default is not stated.

## Q2. How long is the default summary, and does it grow with meeting length?

### Takeaway
**No product publishes a length target** (sentences, words or bullets) for its overview. Scaling with duration happens **implicitly through topic or chapter sections**: the number of chapters or topics grows with the meeting, while the overview stays short. The only explicit statement found is Zoom's (third-party KB) "sections by topic, depending on length".

### Cited Findings
- Zoom: the summary is divided into topic sections "depending on length" — [UNLV IT KB](https://help.unlv.edu/TDClient/33/IT-Support-Portal/KB/Article/2120/AI-Companion-Meeting-Summary) (snippet)
- Fireflies: "Time-stamped Notes" group notes into timestamped chapters (the count therefore follows meeting content) — [Fireflies guide](https://guide.fireflies.ai/articles/9547055509-learn-about-the-fireflies-ai-meeting-summaries)
- Teams: chapters and topics divide the meeting into sections. AI notes need at least 5 minutes — [Microsoft Support](https://support.microsoft.com/office/meeting-recap-in-microsoft-teams-c2e3a0fe-504f-4b2c-bf85-504938f110ef) (snippet)
- Read.ai: per-chapter summaries — [Read support: MCP Server](https://support.read.ai/hc/en-us/articles/49381158409491-MCP-Server) (snippet)
- Otter: the outline is generated live through the recording (it grows as the meeting goes on). The summary email is skipped for meetings of 500 words or fewer that have no action items (a lower bound, not a scaling rule) — [Otter help](https://help.otter.ai/hc/en-us/articles/9156381229079-Meeting-Summary-Overview) (snippet)
- Google moved in the *shorter* direction for the top summary in April 2026 ("shorter and easier to scan") and pushed detail into separate sections — [Workspace Updates, 2026-04](https://workspaceupdates.googleblog.com/2026/04/new-ways-to-customize-ai-generated-meeting-notes.html)
- Zoom's general writing guide (not a product setting) contrasts "Brief" (one page or less) with "Detailed" (multiple pages) summaries — [Zoom blog](https://www.zoom.com/en/blog/how-to-write-a-meeting-summary/) (snippet)

### Inferences
- The design pattern that fits the evidence: keep the overview short and roughly fixed in size, and let topic/chapter sections scale with content (and therefore with duration). Google's 2026 change points the same way: a shorter top summary plus toggleable detail sections.

### Gaps
- No vendor states "N topics per M minutes" or a word budget. Sample outputs of known length were not found in the sources reviewed.

## Q3. Templates and length settings, and their defaults

### Takeaway
Templates are universal. **Explicit length controls exist in only two products: Fireflies (Concise / Detailed) and Google Meet (Standard / Longer).** Neither documents which option is the default.

### Cited Findings
- Fireflies: "Notes Length" = Concise or Detailed, under Customize Notes. Switching costs no AI credits. Default not stated. Extra custom sections cost 1 AI credit each per summary — [Fireflies guide](https://guide.fireflies.ai/articles/9547055509-learn-about-the-fireflies-ai-meeting-summaries)
- Fireflies also suggests disabling the Outline or Keywords apps to get a more concise summary — [Fireflies blog: customize Super Summaries](https://fireflies.ai/blog/how-to-edit-fireflies-super-summaries/) (snippet)
- Google Meet: "Notes length" = Standard ("a concise summary") or Longer ("more details and comprehensive points"). Default not stated. A "preferred level of detail" setting was added in November 2025 — [Google Meet help](https://support.google.com/meet/answer/14754931?hl=en); [Workspace Updates, 2026-04](https://workspaceupdates.googleblog.com/2026/04/new-ways-to-customize-ai-generated-meeting-notes.html)
- Zoom: no brief/detailed toggle found. Templates (9-10 pre-built) and an account-level default template are the lever — [Zoom Community](https://community.zoom.com/t5/Zoom-AI-Companion/Level-up-your-AI-Companion-Meeting-Summaries-with-Zoom-s-Pre/m-p/243879) (snippet)
- Granola: no length setting. Its docs advise writing the desired detail into a custom template (e.g. asking for plenty of detail and numbers) — [Granola docs](https://docs.granola.ai/help-center/taking-notes/customise-notes-with-templates)
- Otter: section toggles in custom templates (Overview / Action Items / Insights / Outline). No length setting found — [Otter help](https://help.otter.ai/hc/en-us/articles/31402572907415-Custom-Meeting-Type-Templates) (snippet)
- Fathom: 12 templates. No length setting found — [Fathom help](https://help.fathom.video/en/articles/640768) (snippet)
- Notion: Auto / Sales Call / Standup / Team Meeting plus custom instructions. No length setting found — [Notion](https://www.notion.com/product/ai-meeting-notes) (snippet)
- tl;dv: built-in and custom templates, applied automatically to matching calls — [tl;dv help](https://intercom.help/tldv/en/articles/7198123-ai-meeting-notes) (snippet)

### Inferences
- When a length control exists, it is a **two-step toggle** (concise vs detailed), not a numeric target. Most products use section toggles and templates instead.

### Gaps
- Default values of the Fireflies and Google length toggles are not documented.
- Teams, Read, Krisp and tl;dv: no length setting found. That is not proof none exists.

## Q4. Complaints (too short / too long / generic) and product responses

### Takeaway
Complaints run both ways. Zoom users complained summaries **shrank** to one paragraph and lost accuracy. Reviewers of Read and Granola say notes sometimes miss details. Granola itself says empty input gives a generic summary. Responses have been section toggles and length options (Fireflies, Google), plus Google shortening its top summary in 2026.

### Cited Findings
- Zoom user: previously received a "full length summary", now "just 1 paragraph summary". No official fix shown in the thread — [Zoom Community: shorter and no longer accurate](https://community.zoom.com/ai-companion-21/meeting-summary-issues-shorter-and-no-longer-accurate-75447) (snippet; page did not load on fetch); a similar thread: [Zoom Community: not as good as it has been](https://community.zoom.com/meetings-2/meeting-summary-with-ai-companion-is-not-as-good-as-it-has-been-75420)
- Granola: "write nothing, and you get a generic summary" (vendor's own guidance) — [Granola blog](https://www.granola.ai/blog/how-to-use-ai-to-take-meeting-notes-a-step-by-step-guide-for-2026) (snippet). G2 reviewers praise detailed notes with next steps, while others say the notes sometimes miss important details — [G2 Granola](https://www.g2.com/products/granola) (snippet)
- Read.ai: a reviewer says summarization sometimes misses key details and context — [G2 Read AI](https://www.g2.com/products/read-ai-read-ai) (snippet). Read itself notes that the AI misses softer, implicit commitments — [Read article](https://www.read.ai/articles/how-to-summarize-a-meeting-methods-templates-ai-tools) (snippet)
- Google responded to readability by making the Summary "shorter and easier to scan" and adding toggleable sections (Apr 2026) — [Workspace Updates](https://workspaceupdates.googleblog.com/2026/04/new-ways-to-customize-ai-generated-meeting-notes.html)
- Fireflies answers "too long / too short" with the Concise/Detailed toggle and by disabling sections — [Fireflies guide](https://guide.fireflies.ai/articles/9547055509-learn-about-the-fireflies-ai-meeting-summaries); [Fireflies blog](https://fireflies.ai/blog/how-to-edit-fireflies-super-summaries/) (snippet)

### Inferences
- The "too short" complaint (Zoom) concerns losing the topic-level body, not the overview being 3-5 sentences. The "too long" response (Google) shortens the overview and keeps the detail in separate sections. Both point to a short fixed overview plus scalable topic sections, rather than a single summary that grows with meeting length.

### Gaps
- Otter, Fathom, tl;dv, Teams, Krisp, Notion: no specific too-short or too-long complaint threads were found within the call budget.
