# Artifact guide: composition (v4)

Use `composition` for multi-part works: reports, dashboards, briefings, pages that mix text, metrics, charts, tables and timelines. A composition is a tree of layout containers plus a pool of leaf components. Create it with `artifact.create`, then change it with `artifact.patch` (never `artifact.update`).

## How to use

### Creating
Pass `content` as a JSON string (a JSON object is also accepted). Short alias keys are allowed on creation; the app assigns UUIDs. Example:
```json
{"schemaVersion":2,"components":{"route":{"name":"绕行通知","type":"Text","props":{"text":"周五北门维修，请从东门进入。"}},"steps":{"name":"东门路线","type":"Steps","props":{"items":[{"title":"沿围墙向东走到书店"},{"title":"在书店旁左转进入东门"}]}}},"layout":{"type":"Page","id":"page","children":[{"ref":"route"},{"ref":"steps"}]},"tray":[]}
```

### Valid mixed report example
The user wants a backlog breakdown with a compact alternative in the tray. Omit alternatives unless requested.
```json
{"schemaVersion":2,"components":{"heading":{"name":"heading","type":"Heading","props":{"text":"积压从 20 件降至 12 件，待审核占一半（示例数据）","level":1}},"chart":{"name":"chart","type":"Chart","props":{"spec":{"schemaVersion":1,"kind":"bar","title":"本周剩余工单","unit":"件","categories":["待审核","待回复","待分派"],"series":[{"name":"积压","values":[6,4,2]}]}}},"callout":{"name":"callout","type":"Callout","props":{"tone":"info","text":"优先检查 6 件待审核工单的等待时间。"}},"metric":{"name":"metric","type":"Metric","props":{"label":"本周积压","value":12,"unit":"件","delta":"-40%"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"heading"},{"ref":"chart"},{"ref":"callout"}]},"tray":["metric"]}
```

### Editing an existing composition

1. `artifact.read` with `view: "outline"` returns `baseVersionId`, `draftRevision` and the layout with real component IDs.
2. Call `artifact.patch` with `artifactId`, that `baseVersionId`, and `operations` (flat objects, at most 200 per call). Batch all edits of one turn into one call when possible.
3. A newly staged work from this turn uses `baseVersionId: "draft"`; pass `draftRevision` from the previous staged result when continuing a draft.
4. Staged changes are previews until the turn ends; the user confirms once before they are saved. Never claim it is already saved.

Operations (ids are real component IDs unless a component was `put` earlier in the same batch, in which case its alias works):

| op | fields | effect |
|---|---|---|
| `put` | `id`, `type`, `name`, `props` (plus optional `parentId` / `beforeId` / `afterId` / `position` to place immediately) | creates a leaf (goes to tray unless placement fields are given) or replaces an existing leaf with the same id |
| `place` | `id`, then `position` `first`/`last` or `parentId` + `beforeId`/`afterId` | moves a tray component into the layout |
| `move` | `id`, same position fields as `place` | reorders a component or container already in the layout |
| `shelve` | `id` | moves a leaf from the layout to tray |
| `swap` | `id`, `with` | swaps a layout leaf with a tray component |
| `setLayout` | `layout`, `tray` (both required) | replaces the whole layout and tray |
| `setTheme` | `theme` | `mode` auto/light/dark, `font` sans/serif, `width` narrow/wide, `spacing` compact/relaxed, `radius` square/round, `accent` #RRGGBB |
| `saveVariant` / `useVariant` | `name` | save / restore a layout+theme variant (max 6 names) |

Examples (each is a separate call; `<...>` values are the real component IDs from the outline):
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"put","id":"summary","type":"Markdown","name":"Summary","props":{"content":"统计口径为周末仍未关闭的工单（示例）。"}},{"op":"place","id":"summary","position":"last"}]}
```
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"move","id":"callout","beforeId":"chart"}]}
```
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"shelve","id":"callout"},{"op":"swap","id":"chart","with":"metric"}]}
```
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"setLayout","layout":{"id":"page","type":"Page","children":[{"ref":"<heading>"},{"id":"detail","type":"Section","title":"积压分布","children":[{"ref":"<chart>"},{"ref":"<callout>"}]}]},"tray":["<metric>"]}]}
```
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"setTheme","theme":{"mode":"dark","accent":"#C8553D"}}]}
```
```json
{"artifactId":"<id>","baseVersionId":"<versionId>","operations":[{"op":"saveVariant","name":"紧凑版"},{"op":"setTheme","theme":{"spacing":"compact"}},{"op":"saveVariant","name":"留白版"},{"op":"useVariant","name":"紧凑版"}]}
```

Rules: containers are `Page`, `Section`, `Grid` (`columns` 1–4), `Stack`; each has a stable `id` and `children`. Every component appears exactly once across layout and tray. Leaf `props` never contain `id`, `type` or `children`. To change a leaf, `put` its id with new `name`/`type`/`props`, or read it with `view: "component"` first. Do not replace a v2 work with visible-only content.

### Component props reference

| type | required | optional |
|---|---|---|
| `Heading` | `text` | `level` 1–4 |
| `Text` | `text` | `tone` default/muted/accent/success/warning/danger, `size` sm/base/lg |
| `Markdown` | `content` | — |
| `Html` | `content` (static, no scripts or external resources) | — |
| `Svg` | `content` (`<svg>` root, `viewBox`) | `title`, `height` 40–1600 |
| `Code` | `code` | `language`, `title` |
| `Quote` | `text` | `author` |
| `Callout` | `text` | `tone` info/success/warning/danger/neutral, `title`, `icon` |
| `Badge` | `text` | `tone` neutral/accent/success/warning/danger/info, `icon` |
| `List` | `items` (strings, or `{text, detail?, icon?}`) | `ordered` |
| `Timeline` | `items` [{`time`, `title`, `description?`, `status` done/current/upcoming/warning/danger, `icon`?}] | — |
| `Steps` | `items` [{`title`, `description?`, `status` done/current/upcoming}] | — |
| `Metric` | `label`, `value` (number or string) | `unit`, `delta` (string), `deltaTone` positive/negative/neutral, `description`, `icon` |
| `Progress` | `label`, `value` (number ≥ 0) | `max` (> 0), `unit`, `tone`, `showValue` |
| `Table` | `columns` [{`key`,`label`,`align`?}], `rows` [{`key`: value}] | `caption` |
| `Chart` | `spec` (ChartSpec v1, see the chart guide) | — |
| `Divider` | — | `label` |
| `Icon` | `name` | `label`, `size` sm/md/lg, `tone` |
| `Chat` | `title` | — |
| `ChatSnapshot` | `messageIds` (completed messages of this conversation) or `messages` [{`role`,`text`}] | — |

Icon names are lowercase kebab-case (e.g. `trend-up`, `calendar`, `check-circle`, `sparkle`), at most 48 characters. Never invent transcripts for `ChatSnapshot`; use `messageIds` only for messages the user explicitly asked to quote.

## Limits (hard, checked on every save)

Whole composition and structure:

| What | Limit |
|---|---|
| Components + containers in total | ≤ 200 |
| Layout nesting depth | ≤ 8 |
| `Chart` components per composition | ≤ 12 |
| Chart data points across the whole composition | ≤ 20,000 |
| Serialized composition | ≤ 2 MiB (and see the 64 KiB per-call limit in the common guide) |
| Alias keys on creation | ASCII letters, digits, `_`, `-`; ≤ 64 characters |
| Saved layout variants | ≤ 6; each name 1–96 bytes, no reserved words |
| Node `id` | ≤ 64 characters, unique across the work |
| Component `name` | ≤ 160 characters |
| Component `type` | ≤ 40 characters |
| Enum values (tone, size, status, …) | must be one of the listed values |

Text length per field (characters):

| Component / field | Max |
|---|---|
| `Page` title / subtitle | 160 / 280 |
| `Section` title / description | 160 / 400 |
| `Divider` label | 80 |
| `Heading` text | 240 |
| `Text` text | 16,000 |
| `Markdown` content | 64,000 |
| `Html` content | 256,000 (still bounded by the 64 KiB call limit) |
| `Svg` content | 512 KiB; must contain `<svg`. `title` ≤ 160 |
| `Code` code / language / title | 64,000 (may be empty) / 48 / 120 |
| `Quote` text / author | 4,000 / 120 |
| `Callout` text / title | 4,000 / 160 |
| `Badge` text | 48 |
| `Icon` name / label | 48 / 80 |
| `Chat` title | 160 |
| `ChatSnapshot` messages / text each | 1–100 messages / 64,000 |
| `Metric` label / string value / unit / delta / description | 80 / 40 / 24 / 48 / 240 |
| `Progress` label / unit | 120 / 24 |
| `List` items / text and detail each | 1–100 items / 600 |
| `Timeline` items | 1–100; `time` ≤ 64, `title` ≤ 160, `description` ≤ 800 |
| `Steps` items | 1–24; `title` ≤ 160, `description` ≤ 600 |
| `Table` columns / rows | 1–50 columns (`key` ≤ 48, `label` ≤ 80) / ≤ 500 rows; each cell ≤ 500 characters; `caption` ≤ 160 |

## How to make it good

**Template trap.** Every brief starts with a KPI grid, repeats the same numbers in a chart and table, then ends with a generic chat widget.

**Better choice.** For a backlog review, lead with the change and show where work remains. For a handover, put unresolved tasks and owners first. Add a timeline only if chronology changes the decision.

**Check.** Remove each leaf mentally. If no question becomes harder to answer, omit it on creation. On edits preserve unrelated leaves, tray and variants.

**Layout.**
- Use `Grid` for direct comparisons when labels fit; use one column for long text.
- Keep depth shallow (Page → Section → Grid/Stack → leaves). Deep nesting is hard to edit.

**Component choice.**
- Numbers that matter: `Metric` (add `delta` and `deltaTone` for change). Many numbers to compare: `Table`. A trend, share or distribution: `Chart`.
- A sequence in time: `Timeline`. A procedure: `Steps`. Tasks or progress toward a goal: `Progress`.
- Narrative text: `Markdown` (headings/lists inside) rather than many `Text` blocks. Use `Callout` sparingly for 1–3 key warnings or takeaways.
- Use `Html` / `Svg` only when no standard component fits; prefer standard components, they theme and edit better.

**Content quality.**
- For analytical reports, titles say the finding ("收入环比增长 5%" beats "收入").
- Keep each `Metric` label short (≤ 8 CJK characters) and give the unit separately.
- Keep table cells short; if a column needs sentences, use a `List` with `detail` instead.
- One idea per `Callout`; at most three callouts per page.

**Theme.** Defaults are fine for most works. Set `accent` only to match a brand or topic colour the user named; use `spacing: "compact"` for dense dashboards and `"relaxed"` for narrative reports.

**Common mistakes.**
- Leaf `props` containing `id`, `type` or `children`.
- A component left in neither layout nor tray, or listed twice.
- Chart `values` whose length differs from `categories`.
- Putting everything in one huge `Markdown` block instead of structured components.
- Sending a 30,000-character report in one `create`: create the skeleton and key sections first, then `patch` the rest in groups.
- Calling `artifact.update` on a composition (use `artifact.patch`).
