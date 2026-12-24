# MuseCanvas Artifact skill (index)

Artifacts are durable, editable, versioned local works shown in the conversation's right-hand Artifact workspace. Tools: `artifact.guide`, `artifact.list`, `artifact.read`, `artifact.create`, `artifact.update`, `artifact.patch`.

**Required before writing:** call `artifact.guide` with the work's `type` once per conversation before the first `artifact.create`, `artifact.update` or `artifact.patch` for that type. A write call made without it is rejected with an instruction to read the guide, then revise the call against it. The guide holds the exact field formats, the size and length limits, and how to make the work look good.

Types: `composition` (multi-part reports and pages, edited with `artifact.patch`), `chart`, `html`, `svg`, `markdown`, `code`. Pick the type that fits the user's goal; when unsure, prefer `composition` for reports and `markdown` for plain documents.

Existing `webapp` artifacts are imported, read-only build output, not original source projects. `artifact.read` returns a bounded file-metadata page; pass `fileOffset` for the next page or `path` and the returned `versionId` to read one exact file. Text reads are limited and binary files return metadata only. Never rewrite their manifests with generic create/update/patch: replacing files requires the user's confirmed directory import. Do not claim a runtime preview works when native validation has disabled it.

Ordinary Q&A, explanations and short snippets stay in chat. Never create test works, never claim something is saved before the tool says so, and never repeat internal IDs in replies.

Before writing, silently test whether swapping the subject would leave the work equally plausible. If so, rebuild around a specific action, relationship or constraint. Follow explicit references and preserve existing style on edits. Guide examples illustrate decisions, never a default layout. Reopen the guide if its details have left context.
