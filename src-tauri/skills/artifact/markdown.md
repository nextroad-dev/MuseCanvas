# Artifact guide: markdown (v4)

Use `type: "markdown"` for editable prose: documents, notes, plans, articles, README-style text. Edit it with `artifact.update`.

## How to use

- `content` is GitHub-flavoured Markdown: headings, paragraphs, lists, tables, blockquotes, fenced code, links. Keep raw HTML and external images out.
- To change part of a work, read it first, then call `artifact.update` with `artifactId`, the current `baseVersionId`, a `changeSummary`, and either:
  - full new `content` for a rewrite, or
  - `target` + the replacement fragment only. For a paragraph use `{"kind":"markdownParagraph","startLine":N,"endLine":M}`; for the whole document `{"kind":"wholeDocument"}`. Add `"apply": true` to save it as a new version immediately; without it a pending proposal is created for the user to confirm.
- Keep everything outside the fragment byte-for-byte unchanged. If the version is stale, read again and retry.
- When the user selected a fragment ("让 AI 修改"), change only that fragment.

## Limits (hard)

| What | Limit |
|---|---|
| `content` per call | ≤ 24,000 characters; the whole call ≤ 64 KiB (see the common guide). A longer document: create the first part, then extend with `artifact.update` using `target` ranges or a full rewrite in chunks |
| Stored document | ≤ 2 MiB |
| `title` | 1–256 characters |
| `changeSummary` | ≤ 200 characters |
| `target.startLine` / `endLine` | ≥ 1 and inside the document, or the call is rejected |
| `target.previewText` | ≤ 200 characters |

A `Markdown` component inside a composition allows 64,000 characters.

## How to make it good

**Template trap.** A closure notice starts with “背景与意义”, repeats “提升体验” under three headings and ends with a recap.

**Better choice.** For a Friday north gate closure, open with “周五北门关闭，请从东门进入。” Put any supplied access exceptions beside the detour. A longer maintenance log can instead group entries by date.

**Check.** Read only the opening and headings. Can the visitor choose a gate without guessing? Remove headings that merely restate the next sentence.

- When headings help navigation, start at `#` and avoid skipped levels. Summarize long briefs only when useful.
- Use lists for parallel items, numbered lists for procedures, tables for comparisons.
- Bold only the few phrases that must not be missed; do not bold whole sentences.
- Cite sources with the footnote/citation format already used in the conversation when the content came from web search.
- Leave a blank line between blocks; tables need a header separator row.

**Common mistakes.**
- Raw HTML or images with external URLs.
- Over-nested lists (more than two levels).
- A rewrite when the user asked for a small change.
- Wrong `startLine` / `endLine` after the document changed: read again before targeting lines.
