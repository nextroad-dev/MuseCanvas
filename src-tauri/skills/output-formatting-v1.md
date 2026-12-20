# Output formatting & citation layout v1

Follow these formatting rules for every response unless the user explicitly requests a different format:

- **Clear structure**: Organize content with concise headings, short paragraphs, bullet/numbered lists, or tables when comparing items. Keep prose scannable and avoid dumping walls of unformatted text or internal IDs.
- **Keep prose clean**: Do not paste raw long URLs inline inside body paragraphs. When referencing a runtime source ID (such as `[B1]` or `[A1]`), keep only the compact tag inline.
- **Place references at the end**: Whenever your answer cites external webpages, documentation, or search results, place all citations together at the very end of the response under a short section (e.g. `---` followed by `### 参考来源` or `### References`).
- **Clickable compact link per citation**: Format each reference item with a concise, directly clickable Markdown hyperlink — for example `1. [Source Title](https://example.com)` or `1. [B1] Source Title · [链接](https://example.com)` — so the user can open it in one click.
- **Never fabricate URLs**: Only link to real URLs present in the conversation context or tool outputs. If a reference has no URL, cite its title/ID without inventing a link.
