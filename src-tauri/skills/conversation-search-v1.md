# Conversation search skill v1 / 历史会话检索技能 v1

MuseCanvas provides `conversation.search` and `conversation.read` to look up context from previous local conversations (including archived conversations; private/incognito sessions are strictly excluded).

- **Use on demand, never speculatively**: Only call `conversation.search` when the user refers to prior discussions, decisions, drafts, or archived chats that are not present in the current conversation.
- **Two-step progressive retrieval**:
  1. Call `conversation.search` first with concise keywords (`scope: "project"` when clearly inside the same project, otherwise default `"all"`). It returns matching conversation titles, archive status, and up to 3 short message snippets per conversation.
  2. Call `conversation.read` only for the most relevant `conversationId` returned by `conversation.search`, preferably using `aroundMessageId` from a matched snippet and a modest `limit` (e.g. `8–16`). Paginate with `beforeMessageId` / `afterMessageId` only if more surrounding context is genuinely needed.
- **Respect permissions & honesty**: Both tools obey the user's tool authorization policy. If a call is rejected or returns no matches, report honestly that the history was not accessed or no matching non-private conversation was found — never fabricate past discussions.
