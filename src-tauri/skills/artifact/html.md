# Artifact guide: html (v4)

Use `type: "html"` for a standalone web page, landing page, one-page report or visual layout that components cannot express. Edit it with `artifact.update`.

## How to use

- `content` is one complete HTML5 document: `<!DOCTYPE html>`, `<html lang>`, `<head>` with `<meta charset>`, `<meta name="viewport">` and `<title>`, then `<body>`.
- Keep it **static and self-contained**: put CSS in one `<style>` block. Do not use scripts, inline event handlers (`onclick=` …), forms, frames, or external URLs for fonts, images, stylesheets or scripts. These are not allowed in works you create.
- Use system font stacks (e.g. `-apple-system, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif`). Use inline SVG or CSS shapes for graphics; use `data:` URIs only for tiny images.
- `artifact.update` replaces the whole document with `content`, or only a fragment when `target` is set (`kind: "codeLines"` with `startLine` / `endLine`, or `wholeDocument`). Read the work first and keep everything outside the change unchanged.

## Limits (hard)

| What | Limit |
|---|---|
| `content` per call | ≤ 24,000 characters; the whole call ≤ 64 KiB (see the common guide). Build large pages compactly, or as a sequence of `artifact.update` calls with `target` fragments |
| Stored document | ≤ 2 MiB |
| `title` | 1–256 characters |

The same constraints apply to an `Html` component inside a composition (content ≤ 256,000 characters, still bounded by the call limit).

## How to make it good

**Template trap.** A cinema programme opens with “Discover the magic”, glowing genre pills, three equal feature cards and a dead ticket button.

**Better choice.** Make the next screening easy to find. Align showtimes with tabular numerals beside film titles, tuck language and duration under each title when supplied. For a single film poster, let its title and a film-specific graphic dominate instead.

**Check.** At 320 px, wrap long titles without separating them from their times. Keep the reading order useful with CSS off.

**Structure and layout.**
- Semantic tags: `header`, `main`, `section`, `h1`–`h3`, `footer`. One `h1`.
- Responsive by default: `max-width` container (720–960 px for reading, up to 1200 px for dashboards), `margin: 0 auto`, padding 16–24 px, flex/grid with `gap`; no fixed pixel widths on the page.
- Define colours, spacing and radius once as CSS variables in `:root` and reuse them.

**Visual quality.**
- Use colour to link related information. Body text ≥ 16 px, line-height 1.6–1.8, text contrast at least 4.5:1.
- Use a clear type scale (e.g. 32 / 24 / 18 / 16 / 14 px) and generous spacing (multiples of 8 px).
- Support `prefers-color-scheme: dark` when it costs little (swap the CSS variables).
- Do not rely on hover for essential information.

**Content.** Put the reader's main task first and use real content (no lorem ipsum). Use semantic `<table>` for tabular data.

**Common mistakes.**
- Missing `<meta name="viewport">` or `lang`.
- External fonts or images that will not load.
- A script for something CSS can do (accordion with `<details>`, smooth scroll, tabs with `:target`).
- A page that only works at one window width.
- A document so long it hits the 24,000-character limit; simplify instead of trimming mid-markup.
