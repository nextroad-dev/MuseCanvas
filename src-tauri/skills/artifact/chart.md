# Artifact guide: chart (v4)

Use `type: "chart"` for a single standalone chart. For a chart inside a report use a `Chart` component (`props.spec`) in a composition; the same ChartSpec and limits apply. Edit a standalone chart with `artifact.update` (full `content`).

## How to use

`content` is one ChartSpec v1 JSON document. `schemaVersion: 1` plus `kind`:

| kind | fields |
|---|---|
| `line`, `area`, `bar`, `stackedBar` | `categories: [string]`, `series: [{name, values: [number\|null]}]`. Each `values` array must have exactly as many items as `categories` |
| `pie`, `donut` | `data: [{name, value}]`, `value` ≥ 0 |
| `scatter` | `series: [{name, points: [[x, y]]}]`, optional `xAxisLabel` / `yAxisLabel` |
| `radar` | `indicators: [{name, max}]` (`max` > 0), `series: [{name, values}]` with one value ≥ 0 per indicator |
| `heatmap` | `xCategories`, `yCategories`, `values: [[xIndex, yIndex, value\|null]]` (indexes inside the category lists) |

Optional on every kind: `title`, `subtitle`, `unit`, `showLegend` (boolean), `showZoom` (boolean). Any other key is rejected.

Example (`content` of a standalone chart):
```json
{"schemaVersion":1,"kind":"line","title":"1 至 3 月活跃用户逐月增加","subtitle":"示例数据","unit":"万人","categories":["1月","2月","3月"],"series":[{"name":"活跃用户","values":[12.5,14.1,16.8]}]}
```

Never pass raw ECharts `option`, JS functions, `formatter` strings, links or HTML tooltips; they are not part of the spec and are rejected. Numbers must be finite (no NaN / Infinity); use `null` for a missing value in `line` / `area` / `bar` / `stackedBar` / `heatmap`.

## Limits (hard)

| What | Limit |
|---|---|
| `kind` | one of the kinds above (≤ 32 characters) |
| `title` / `subtitle` / `unit` | 120 / 200 / 32 characters |
| Categories (`categories`) | 1–500 items, each ≤ 80 characters |
| Series per chart | 1–20; series `name` ≤ 80 characters |
| `pie` / `donut` slices | 1–50; `name` ≤ 80 |
| `scatter` axis labels | ≤ 64 characters each; each series needs ≥ 1 point |
| `radar` | 3–20 indicators, 1–10 series |
| `heatmap` axes | 1–60 items per axis, each label ≤ 64 characters |
| Data points | ≤ 20,000 per composition (counted across all charts); a standalone chart counts its own points |
| Charts in one composition | ≤ 12 |
| Chart content | ≤ 2 MiB, and the 64 KiB per-call limit applies |

## How to make it good

**Template trap.** Three monthly return rates shown as pie slices imply a shared whole. A title claiming a campaign caused the change adds unsupported certainty.

**Better choice.** For illustrative rates of 4%, 7%, 5%, plot a line in calendar order with unit %. Name the middle-month peak. For ranking independent stores use sorted bars instead.

**Check.** Read the title against the values. Check denominators, period order and units. Never turn missing observations into zero or silently aggregate away a peak.

**Pick the kind from the question.**
- Change over time → `line` (many points) or `area` (volume feel); compare categories → `bar`; parts of a whole that add to 100% with ≤ 6 slices → `pie` / `donut`; composition across categories → `stackedBar`.
- Relationship between two numbers → `scatter`; profile across 3–8 dimensions → `radar`; intensity across two dimensions → `heatmap`.
- If a `pie` needs more than 6 slices, switch to `bar` sorted by value.

**Readable by default.**
- Always set `title` (say what is shown) and `unit` when values have one. Add `subtitle` for the period or data source.
- Keep category labels short (≤ 6 CJK characters); sort `bar` categories by value unless they have a natural order (time, rank).
- Keep series ≤ 5 per chart; more series become unreadable. Split into two charts instead.
- Keep `showLegend: true` when there is more than one series; leave it off for a single series.
- Use `showZoom` only when there are many (> 30) categories or points.

**Honest data.** Use the user's data; if you have to illustrate, state "示例数据" in the `subtitle` and say so in your reply. Never invent precise-looking figures for real entities.

**Common mistakes.**
- `values` length different from `categories` length.
- Series `name` repeated or empty.
- `pie` values that are negative or all zero.
- Putting units inside the numbers (`"12%"`); use numbers plus `unit`.
- Sending 1,000+ points when 50–200 aggregated points tell the story.
