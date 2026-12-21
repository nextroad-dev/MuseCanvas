/**
 * Browser-preview mock implementations for 082 creative workspace commands (A08-F08).
 * Strictly typed against `src/lib/contract.ts`, offline-only, zero `any`.
 */
import type {
  AppError,
  Conversation,
  ConversationBatchInput,
  ConversationBatchResult,
  ConversationPurgeInput,
  Message,
  ScreenCaptureAnnotation,
  ScreenCaptureCommitResult,
  ScreenCaptureRequest,
  ScreenCaptureStageResult,
  ShortcutBinding,
  SmartFilter,
  WindowBounds,
  WindowWorkspaceState,
} from './contract'

export interface Mock082Context {
  conversations: Conversation[]
  messages: Message[]
  newId: () => string
  later: <T>(value: T, ms?: number) => Promise<T>
  fail: (e: AppError, ms?: number) => Promise<never>
}

const err = (kind: AppError['kind'], message: string): AppError => ({ kind, message })

export function createWorkspace082Mock(ctx: Mock082Context) {
  let shortcuts: ShortcutBinding[] = []
  const smartFilters: SmartFilter[] = []
  const batchCache = new Map<string, ConversationBatchResult>()
  const windowStates: WindowWorkspaceState[] = []
  const stagedCaptures = new Map<string, ScreenCaptureStageResult>()

  return {
    // ---- A08 shortcuts
    shortcutBindingsGet: () => ctx.later([...shortcuts], 10),
    shortcutBindingsSet: (bindings: ShortcutBinding[]) => {
      shortcuts = bindings.map((b, i) => {
        const conflict = bindings.find(
          (other, j) => i !== j && other.scope === b.scope && other.chord.toLowerCase() === b.chord.toLowerCase(),
        )
        return { ...b, conflictWith: conflict?.commandId ?? null }
      })
      return ctx.later([...shortcuts], 10)
    },

    // ---- A09 favorites & smart filters
    messageSetFavorite: (messageId: string, favorite: boolean) => {
      const m = ctx.messages.find((x) => x.id === messageId)
      if (!m) return ctx.fail(err('notFound', '消息不存在'))
      m.favorite = favorite
      return ctx.later({ ...m }, 10)
    },
    smartFilterList: (projectId: string | null = null) =>
      ctx.later(
        projectId ? smartFilters.filter((f) => f.projectId === projectId) : [...smartFilters],
        10,
      ),
    smartFilterSave: (
      name: string,
      filterAst: Record<string, unknown>,
      projectId: string | null = null,
      id: string | null = null,
    ) => {
      const trimmed = name.trim()
      if (!trimmed) return ctx.fail(err('invalid', '筛选名称不能为空'))
      const now = Date.now()
      const existingIdx = id ? smartFilters.findIndex((f) => f.id === id) : -1
      const entry: SmartFilter = {
        id: existingIdx >= 0 ? smartFilters[existingIdx].id : (id ?? ctx.newId()),
        name: trimmed,
        projectId,
        filterAst: structuredClone(filterAst),
        createdAt: existingIdx >= 0 ? smartFilters[existingIdx].createdAt : now,
        updatedAt: now,
      }
      if (existingIdx >= 0) smartFilters[existingIdx] = entry
      else smartFilters.unshift(entry)
      return ctx.later({ ...entry }, 10)
    },
    smartFilterDelete: (id: string) => {
      const idx = smartFilters.findIndex((f) => f.id === id)
      if (idx === -1) return ctx.fail(err('notFound', '筛选条件不存在'))
      smartFilters.splice(idx, 1)
      return ctx.later(undefined, 10)
    },

    // ---- A10 batch actions
    conversationBatchAction: (input: ConversationBatchInput): Promise<ConversationBatchResult> => {
      const cached = batchCache.get(input.requestId)
      if (cached) {
        return ctx.later({ ...cached, idempotentReplay: true }, 10)
      }
      const itemResults = input.ids.map((cid) => {
        const c = ctx.conversations.find((x) => x.id === cid)
        if (!c) return { id: cid, ok: false, error: '会话不存在' }
        if (input.action === 'archive') {
          c.archived = true
          c.archivedAt = Date.now()
        } else if (input.action === 'unarchive') {
          c.archived = false
          c.archivedAt = null
        } else if (input.action === 'move') {
          c.projectId = input.target ?? null
        } else if (input.action === 'tag' && input.target) {
          const tags = new Set(c.tags ?? [])
          tags.add(input.target.trim())
          c.tags = [...tags]
        } else if (input.action === 'untag' && input.target) {
          c.tags = (c.tags ?? []).filter((t) => t !== input.target)
        }
        return { id: cid, ok: true, error: null }
      })
      const res: ConversationBatchResult = {
        requestId: input.requestId,
        idempotentReplay: false,
        itemResults,
      }
      batchCache.set(input.requestId, res)
      return ctx.later(res, 15)
    },

    // ---- A11 trash / restore / purge
    conversationTrash: (conversationId: string) => {
      const c = ctx.conversations.find((x) => x.id === conversationId)
      if (!c) return ctx.fail(err('notFound', '会话不存在'))
      c.deletedAt = Date.now()
      c.originalProjectId = c.originalProjectId ?? c.projectId ?? null
      return ctx.later({ ...c }, 10)
    },
    conversationRestore: (conversationId: string, fallbackProjectId: string | null = null) => {
      const c = ctx.conversations.find((x) => x.id === conversationId)
      if (!c) return ctx.fail(err('notFound', '会话不存在'))
      c.deletedAt = null
      c.projectId = fallbackProjectId ?? c.originalProjectId ?? c.projectId ?? null
      c.originalProjectId = null
      return ctx.later({ ...c }, 10)
    },
    conversationPurge: (input: ConversationPurgeInput) => {
      if (!input.purgeConfirmed) {
        return ctx.fail(err('invalid', '永久删除前必须完成二次确认'))
      }
      const idx = ctx.conversations.findIndex((x) => x.id === input.conversationId)
      if (idx >= 0) ctx.conversations.splice(idx, 1)
      return ctx.later(undefined, 10)
    },

    // ---- A12 detached window & bounds reclaim
    windowDetachConversation: (
      conversationId: string,
      viewMode: string | null = null,
      bounds: WindowBounds | null = null,
    ) => {
      const entry: WindowWorkspaceState = {
        windowId: `detached-${ctx.newId()}`,
        viewMode: viewMode ?? 'detached',
        bounds: bounds ?? { x: 80, y: 80, width: 1080, height: 760 },
        conversationId,
        revision: 1,
      }
      windowStates.push(entry)
      return ctx.later(entry, 10)
    },
    windowReclaimBounds: (
      windowId: string,
      bounds: WindowBounds,
      screenWidth: number | null = null,
      screenHeight: number | null = null,
    ) => {
      const sw = Math.max(800, screenWidth ?? 1920)
      const sh = Math.max(600, screenHeight ?? 1080)
      const width = Math.min(Math.max(480, bounds.width), sw)
      const height = Math.min(Math.max(360, bounds.height), sh)
      const clamped: WindowBounds = {
        x: Math.min(Math.max(0, bounds.x), sw - width),
        y: Math.min(Math.max(0, bounds.y), sh - height),
        width,
        height,
      }
      const existing = windowStates.find((w) => w.windowId === windowId)
      if (existing) {
        existing.bounds = clamped
        existing.revision += 1
        return ctx.later({ ...existing }, 10)
      }
      const created: WindowWorkspaceState = {
        windowId,
        viewMode: 'normal',
        bounds: clamped,
        conversationId: null,
        revision: 1,
      }
      windowStates.push(created)
      return ctx.later(created, 10)
    },
    windowSummonMain: (): Promise<WindowWorkspaceState> =>
      ctx.later({
        windowId: 'main',
        viewMode: 'normal',
        bounds: { x: 0, y: 0, width: 1280, height: 800 },
        conversationId: null,
        revision: 1,
      }, 10),

    // ---- A13 screen capture & annotation
    captureScreenRegion: (request: ScreenCaptureRequest): Promise<ScreenCaptureStageResult> => {
      const tempId = ctx.newId()
      const staged: ScreenCaptureStageResult = {
        tempId,
        previewBase64: request.pngBase64 ?? 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=',
        width: request.region.width,
        height: request.region.height,
        sha256: `mock-cap-${tempId}`,
      }
      stagedCaptures.set(tempId, staged)
      return ctx.later(staged, 15)
    },
    captureCommitAnnotated: (
      annotation: ScreenCaptureAnnotation,
      _flattenedPngBase64: string | null = null,
    ): Promise<ScreenCaptureCommitResult> => {
      const staged = stagedCaptures.get(annotation.tempId)
      if (!staged) return ctx.fail(err('notFound', '临时截图不存在或已取消'))
      stagedCaptures.delete(annotation.tempId)
      return ctx.later({
        attachmentId: `att-${ctx.newId()}`,
        sha256: staged.sha256,
        width: staged.width,
        height: staged.height,
      }, 15)
    },
    captureCancelTemp: (tempId: string) => {
      const existed = stagedCaptures.delete(tempId)
      return ctx.later(existed, 10)
    },
  }
}
