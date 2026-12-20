# Artifact guide: code (v4)

Use `type: "code"` for scripts, configuration, queries and other code the user wants to keep and edit. Edit it with `artifact.update`.

## How to use

- Always pass an accurate `language` on creation (`python`, `typescript`, `rust`, `sql`, `json`, `bash`, …). Never claim the code was executed or tested.
- `content` is the plain source text, without surrounding Markdown fences.
- To change part of a work, read it first, then `artifact.update` with `artifactId`, the current `baseVersionId`, `changeSummary`, and either full new `content` or `target` + the replacement fragment: `{"kind":"codeLines","startLine":N,"endLine":M}` or `{"kind":"wholeDocument"}`. Add `"apply": true` to save immediately; otherwise a pending proposal is created.
- The replacement fragment replaces exactly the lines `startLine`–`endLine`; include the complete replacement lines, with the original indentation. Keep all other lines unchanged.

## Limits (hard)

| What | Limit |
|---|---|
| `content` per call | ≤ 24,000 characters; the whole call ≤ 64 KiB (see the common guide). Split very long files into modules, or build up with several `artifact.update` calls |
| `language` | ≤ 64 characters |
| Stored document | ≤ 2 MiB |
| `title` | 1–256 characters (use a file name such as `report.py`) |
| `changeSummary` | ≤ 200 characters |
| `target.startLine` / `endLine` | ≥ 1 and inside the document |

A `Code` component inside a composition allows 64,000 characters, `language` ≤ 48 and `title` ≤ 120.

## How to make it good

**Template trap.** A request to deduplicate strings in order produces a service class, configuration loader and demo CLI. A bare set also loses the ordering contract.

**Better choice.** For hashable strings on Python 3.7+, a function returning `list(dict.fromkeys(items))` keeps first occurrences. Match the existing signature and runtime. Add a CLI only if the task needs one.

**Check.** Trace [B, A, B] to [B, A] and an empty input to an empty result. Distinguish reasoning from tests actually run.

- Make it runnable as-is: imports, entry point, and sensible error handling for the main failure modes.
- Match the user's language, version and style conventions; prefer the standard library unless the user names a package.
- Comment the non-obvious "why", not the obvious "what". Keep functions small and names descriptive.
- Put configuration constants at the top; never embed secrets or real credentials.
- In your reply, mention how to run it and any assumptions, in one or two sentences.

**Common mistakes.**
- Wrapping `content` in ``` fences.
- Missing or wrong `language`, which breaks highlighting.
- Replacing the wrong line range after the file changed: read again before targeting lines.
- Dropping indentation in a line-range replacement.
