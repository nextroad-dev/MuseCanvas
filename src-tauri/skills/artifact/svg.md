# Artifact guide: svg (v4)

Use `type: "svg"` for an illustration, icon, diagram, flowchart, poster or infographic. Edit it with `artifact.update`.

## How to use

- `content` is one self-contained SVG document with an `<svg>` root element. Always set `xmlns="http://www.w3.org/2000/svg"` and a `viewBox` (for example `viewBox="0 0 800 450"`); do not rely on fixed `width`/`height` alone.
- Internal `#id` references (`<use href="#a">`, `fill="url(#grad)"`, `<clipPath>`, `<defs>`) are allowed. Scripts, event handlers, `<foreignObject>` with scripts, and external URLs (images, fonts, stylesheets) are forbidden.
- Text uses system fonts (`font-family="-apple-system, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif"`); set `font-size` explicitly and use `text-anchor` for alignment.
- `artifact.update` replaces the whole document with `content`, or only a fragment when `target` is set (`codeLines` with `startLine` / `endLine`, or `wholeDocument`). Read first; keep everything else unchanged.

## Limits (hard)

| What | Limit |
|---|---|
| `content` per call | ≤ 24,000 characters; the whole call ≤ 64 KiB (see the common guide) |
| Stored document | ≤ 2 MiB |
| `Svg` component inside a composition | content ≤ 512 KiB, must contain `<svg`; `title` ≤ 160 characters; `height` 40–1600 |
| `title` | 1–256 characters |

## How to make it good

**Template trap.** A water cycle drawn as four identical boxes in a row hides the return path.

**Better choice.** Draw the land profile and water surface first. Route evaporation upward and rain downward, with runoff returning along the slope. Label the paths in adjacent empty space.

**Check.** Trace the cycle at thumbnail size. Check arrow direction, label bounds and every edge of the viewBox. A symbol may need no visible title.

**Composition.**
- Pick the canvas by purpose: 16:9 (`0 0 1280 720`) for slides and banners, 4:3 or 1:1 for cards and icons, tall (`0 0 800 1200`) for posters and infographics.
- Keep margins of at least 5% of the width; align elements to a simple grid; group related parts with `<g>`.
- Visual hierarchy: give the subject priority. Use size and contrast to separate labels from primary shapes.

**Diagrams.**
- Flowcharts: one direction (top→bottom or left→right), uniform box sizes, short labels (≤ 12 CJK characters), arrowheads via `<marker>` in `<defs>`.
- Make sure text fits its container: estimate about 1 em per CJK character and 0.55 em per Latin character, and leave padding.
- Keep contrast high (text vs background ≥ 4.5:1); do not put text over busy graphics without a backing shape.

**Efficiency.** Reuse shapes with `<defs>` + `<use>`; round coordinates to integers; avoid thousands of path points (the 24,000-character call limit is quickly reached by complex traced paths). Simplify the drawing instead.

**Common mistakes.**
- Missing `viewBox` (the image does not scale).
- Text that overflows or overlaps because widths were not estimated.
- External `<image href="https://…">` or web fonts.
- Using `<style>` rules with `@import`.
- Over-detailed art that cannot fit in the size limits.
