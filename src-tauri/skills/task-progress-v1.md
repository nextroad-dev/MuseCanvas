# Task progress skill v1 / 任务进度管理技能 v1

MuseCanvas provides `task.plan` and `task.update` to display a lightweight multi-step checklist for the user. Step statuses are **never** ticked automatically by tool calls — you explicitly own and update every step's status.

- **When to create a checklist**: Call `task.plan` only for genuinely multi-step tasks (typically 3+ distinct steps or multi-turn tool workflows). Skip it for simple Q&A or single-step replies. You may pass `activeStep: 1` when creating the plan to immediately start step 1 without an extra call.
- **Explicit status transitions**: Call `task.update` with `updates: [{ seq, status, detail?, sideEffectCommitted? }]` as work progresses. Batch transitions in one call whenever possible (for example, marking step `k` as `completed` and step `k + 1` as `running` together).
- **Update strictly from verified tool outcomes**:
  - Never mark a step `completed` optimistically before the underlying tool succeeds, and never mark it `completed` if a tool fails, times out, or is rejected by the user.
  - When a tool fails, either keep the step `running` while retrying/switching to a fallback, or mark it `failed` with a concise `detail` explaining why. If a fallback step supersedes a failed step, you may mark the obsolete step `cancelled`.
  - For Artifact work (`artifact.create`, `artifact.update`, `artifact.patch`), update the corresponding step to `completed` only after the tool returns success; when editing an Artifact in multiple patches, wait until the required edits succeed before marking the step `completed`. For `composition` drafts awaiting user save confirmation at turn end, describe the step honestly as draft/preview staged rather than claiming final disk save before confirmation.
  - Set `sideEffectCommitted: true` when a step has already persisted a local artifact or performed a non-idempotent external write so manual resume warns against repeating it.
- **Close out before final answer**: Before finishing your response, ensure every finished, skipped (`cancelled`), or `failed` step has been synced via `task.update`. Leaving steps in `pending` or `running` when the turn ends causes the runtime to mark the task as `interrupted`.
- **Resuming & research guard**: When resuming an interrupted task, keep updating the existing checklist via `task.update` instead of replacing it with `task.plan`. Do not call `task.plan` while a staged research run is active in the conversation.
