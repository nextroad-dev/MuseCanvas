import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArchiveIcon,
  ArrowSquareOutIcon,
  CaretDownIcon,
  CaretRightIcon,
  ChatCircleIcon,
  CopyIcon,
  DotsThreeIcon,
  FileTextIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
} from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell, AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import { NavItem } from '@/components/ui/nav-item'
import { PreferenceRow } from '@/components/ui/preference-row'
import { Select, type SelectGroup } from '@/components/ui/select'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
  MENU_OPTION_IDLE,
} from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { dialogPanelVariants, SPRING_SNAPPY, viewFadeVariants } from '@/lib/motion'
import type {
  Conversation,
  ProjectDeleteImpact,
  ProjectDetail,
  ProjectStyleOverride,
  ProjectSummary,
  StyleConfig,
} from '@/lib/contract'
import { useStore } from '@/state/store'
import {
  BUILTIN_STYLE_PRESETS,
  DEFAULT_STYLE_CONFIG,
  StyleConfigFields,
  describeStyleConfigTags,
  formatStyleSummary,
  resolvePackConfig,
  resolveProjectStyleConfig,
} from '@/features/settings/style-editor'
import {
  CopyArtifactDialog,
  type CopyArtifactTarget,
} from '@/features/library/copy-artifact-dialog'
import { defaultLibraryClient, type LibraryClient } from '@/features/library/library-client'
import {
  artifactTypeLabel,
  formatShortTimestamp,
} from '@/features/library/search-helpers'
import {
  defaultProjectClient,
  shortProjectId,
  type ProjectClient,
} from './project-client'
import {
  PROJECT_ICON_OPTIONS,
  PROJECT_TEMPLATES,
  ProjectIcon,
} from './project-presets'
import {
  ACCEPTED_INPUT_EXTENSIONS,
  validateAttachmentBatch,
} from '@/features/attachments/attachment-helpers'
import { ProjectAssetList } from '@/features/attachments'

type ProjectTab = 'conversations' | 'artifacts' | 'assets' | 'instructions'

export interface ProjectsViewProps {
  allConversations: Conversation[]
  activeConversationId: string | null
  selectedProjectId?: string | null
  onSelectProject?: (projectId: string | null) => void
  onOpenConversation: (conversationId: string) => void
  onOpenArtifact: (conversationId: string, artifactId: string, versionId: string | null) => void
  onProjectsChanged?: () => void
  client?: ProjectClient
  libraryClient?: LibraryClient
}

export function ProjectsView({
  allConversations,
  activeConversationId,
  selectedProjectId: controlledProjectId,
  onSelectProject,
  onOpenConversation,
  onOpenArtifact,
  onProjectsChanged,
  client = defaultProjectClient,
  libraryClient = defaultLibraryClient,
}: ProjectsViewProps) {
  const [includeArchived, setIncludeArchived] = useState(false)
  const [projects, setProjects] = useState<ProjectSummary[]>([])
  const [internalSelectedId, setInternalSelectedId] = useState<string | null>(null)
  const [detail, setDetail] = useState<ProjectDetail | null>(null)
  const [tab, setTab] = useState<ProjectTab>('conversations')
  const [loadingList, setLoadingList] = useState(false)
  const [loadingDetail, setLoadingDetail] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [statusNote, setStatusNote] = useState<string | null>(null)

  const [createOpen, setCreateOpen] = useState(false)
  const [renameOpen, setRenameOpen] = useState(false)
  const [deleteImpact, setDeleteImpact] = useState<ProjectDeleteImpact | null>(null)
  const [detachAssetId, setDetachAssetId] = useState<{ id: string; name: string } | null>(null)
  const [copyTarget, setCopyTarget] = useState<CopyArtifactTarget | null>(null)
  const [convToMoveIn, setConvToMoveIn] = useState('')
  const [instructionDraft, setInstructionDraft] = useState('')
  const [savingInstructions, setSavingInstructions] = useState(false)
  const [savingStyle, setSavingStyle] = useState(false)
  const [customStyleDraft, setCustomStyleDraft] = useState<StyleConfig | null>(null)
  const styleNoteTimerRef = useRef<number | null>(null)
  const globalStyleProfile = useStore((s) => s.preferences.styleProfile)
  const customStylePacks = useStore((s) => s.stylePacks)
  const [creatingConversation, setCreatingConversation] = useState(false)
  const [historyOpen, setHistoryOpen] = useState(false)
  const [moreMenuOpen, setMoreMenuOpen] = useState(false)
  const [importingAsset, setImportingAsset] = useState(false)
  const assetInputRef = useRef<HTMLInputElement | null>(null)
  const moreMenuRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!moreMenuOpen) return
    const onPointerDown = (e: PointerEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(e.target as Node)) {
        setMoreMenuOpen(false)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setMoreMenuOpen(false)
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [moreMenuOpen])

  const selectedId = controlledProjectId !== undefined ? controlledProjectId : internalSelectedId
  const setSelectedId = useCallback(
    (id: string | null) => {
      if (onSelectProject) onSelectProject(id)
      else setInternalSelectedId(id)
    },
    [onSelectProject],
  )

  const duplicateNames = useMemo(() => {
    const counts = new Map<string, number>()
    for (const entry of projects) {
      counts.set(entry.project.name, (counts.get(entry.project.name) ?? 0) + 1)
    }
    const dups = new Set<string>()
    for (const [name, count] of counts.entries()) {
      if (count > 1) dups.add(name)
    }
    return dups
  }, [projects])

  const loadList = useCallback(async () => {
    setLoadingList(true)
    setError(null)
    try {
      const list = await client.list(includeArchived)
      setProjects(list)
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载项目列表失败。')
    } finally {
      setLoadingList(false)
    }
  }, [client, includeArchived])

  const loadDetail = useCallback(
    async (projectId: string) => {
      setLoadingDetail(true)
      setError(null)
      try {
        const next = await client.get(projectId)
        setDetail(next)
        setInstructionDraft(next.currentInstructions?.content ?? '')
        setCustomStyleDraft(
          next.project.styleOverride?.mode === 'custom'
            ? next.project.styleOverride.config
            : null,
        )
      } catch (err) {
        setError(err instanceof Error ? err.message : '加载项目详情失败。')
        setDetail(null)
      } finally {
        setLoadingDetail(false)
      }
    },
    [client],
  )

  useEffect(() => {
    void loadList()
  }, [loadList])

  useEffect(() => {
    if (styleNoteTimerRef.current !== null) {
      window.clearTimeout(styleNoteTimerRef.current)
      styleNoteTimerRef.current = null
    }
    if (!selectedId) {
      setDetail(null)
      setInstructionDraft('')
      setCustomStyleDraft(null)
      return
    }
    void loadDetail(selectedId)
  }, [selectedId, loadDetail])

  useEffect(() => {
    return () => {
      if (styleNoteTimerRef.current !== null) {
        window.clearTimeout(styleNoteTimerRef.current)
      }
    }
  }, [])

  const refreshAll = async (projectId?: string | null) => {
    await loadList()
    const target = projectId !== undefined ? projectId : selectedId
    if (target) await loadDetail(target)
    onProjectsChanged?.()
  }

  const handleCreate = async (
    name: string,
    description: string,
    initialInstructions: string,
    icon: string,
  ) => {
    const created = await client.create(
      name,
      description || null,
      initialInstructions || null,
      icon || 'folder',
    )
    setCreateOpen(false)
    setSelectedId(created.id)
    setStatusNote(`已创建项目「${created.name}」`)
    await refreshAll(created.id)
  }

  const handleRename = async (name: string, description: string, icon: string) => {
    if (!detail) return
    await client.rename(detail.project.id, name)
    if (description !== detail.project.description) {
      await client.updateDescription(detail.project.id, description)
    }
    if (icon && icon !== detail.project.icon) {
      await client.updateIcon(detail.project.id, icon)
    }
    setRenameOpen(false)
    setStatusNote(`已更新项目「${name}」信息。`)
    await refreshAll(detail.project.id)
  }

  const handleToggleArchived = async () => {
    if (!detail) return
    const nextArchived = !detail.project.archived
    await client.setArchived(detail.project.id, nextArchived)
    setStatusNote(nextArchived ? '项目已归档，仍可随时查看与恢复。' : '项目已取消归档。')
    await refreshAll(detail.project.id)
  }

  const handleRequestDelete = async () => {
    if (!detail) return
    try {
      const impact = await client.deleteImpact(detail.project.id)
      setDeleteImpact(impact)
    } catch (err) {
      setError(err instanceof Error ? err.message : '无法读取删除影响。')
    }
  }

  const handleConfirmDelete = async () => {
    if (!deleteImpact) return
    const id = deleteImpact.projectId
    setDeleteImpact(null)
    try {
      const res = await client.remove(id)
      setStatusNote(
        `已移除项目，${res.unassignedConversations} 个会话已转为独立会话，作品与源文件均未删除。`,
      )
      setSelectedId(null)
      await refreshAll(null)
    } catch (err) {
      setError(err instanceof Error ? err.message : '移除项目失败。')
    }
  }

  const handleMoveConversation = async (conversationId: string, projectId: string | null) => {
    if (!detail) return
    try {
      await client.moveConversation(conversationId, projectId)
      setConvToMoveIn('')
      setStatusNote(projectId ? '已移入本项目。' : '已移出为独立会话。')
      await refreshAll(detail.project.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '移动会话失败。')
    }
  }

  const handleSaveInstructions = async () => {
    if (!detail || savingInstructions) return
    setSavingInstructions(true)
    setError(null)
    try {
      await client.updateInstructions(detail.project.id, instructionDraft)
      setStatusNote('已保存')
      await refreshAll(detail.project.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '保存项目指令失败。')
    } finally {
      setSavingInstructions(false)
    }
  }

  const persistProjectStyleOverride = useCallback(
    async (
      projectId: string,
      nextOverride: ProjectStyleOverride | null,
      notice?: string,
    ) => {
      setSavingStyle(true)
      setError(null)
      try {
        const updatedProject = await client.updateStyleOverride(projectId, nextOverride)
        setDetail((prev) =>
          prev && prev.project.id === projectId
            ? { ...prev, project: updatedProject }
            : prev,
        )
        setProjects((prev) =>
          prev.map((entry) =>
            entry.project.id === projectId
              ? { ...entry, project: updatedProject }
              : entry,
          ),
        )
        if (notice) setStatusNote(notice)
        onProjectsChanged?.()
      } catch (err) {
        setError(err instanceof Error ? err.message : '更新项目风格失败。')
      } finally {
        setSavingStyle(false)
      }
    },
    [client, onProjectsChanged],
  )

  const handleProjectStyleSelect = (value: string) => {
    if (!detail) return
    if (styleNoteTimerRef.current !== null) {
      window.clearTimeout(styleNoteTimerRef.current)
      styleNoteTimerRef.current = null
    }
    if (value === 'inherit') {
      setCustomStyleDraft(null)
      void persistProjectStyleOverride(detail.project.id, null, '已恢复继承全局风格')
      return
    }
    if (value === 'custom') {
      const resolved = resolveProjectStyleConfig(
        detail.project.styleOverride,
        globalStyleProfile,
        customStylePacks,
      )
      const initial = { ...resolved.config }
      setCustomStyleDraft(initial)
      void persistProjectStyleOverride(
        detail.project.id,
        { mode: 'custom', config: initial },
        '已切换为项目自定义风格',
      )
      return
    }
    if (value.startsWith('pack:')) {
      const packId = value.slice('pack:'.length)
      const snapshot = resolvePackConfig(packId, customStylePacks, DEFAULT_STYLE_CONFIG)
      setCustomStyleDraft(null)
      void persistProjectStyleOverride(
        detail.project.id,
        { mode: 'pack', packId, snapshot },
        '已更新项目风格',
      )
    }
  }

  const handleProjectCustomConfigChange = (nextConfig: StyleConfig) => {
    if (!detail) return
    const prevNote = customStyleDraft?.extraNote ?? ''
    setCustomStyleDraft(nextConfig)
    if (styleNoteTimerRef.current !== null) {
      window.clearTimeout(styleNoteTimerRef.current)
      styleNoteTimerRef.current = null
    }
    const projectId = detail.project.id
    if (nextConfig.extraNote !== prevNote) {
      styleNoteTimerRef.current = window.setTimeout(() => {
        styleNoteTimerRef.current = null
        void persistProjectStyleOverride(projectId, { mode: 'custom', config: nextConfig })
      }, 350)
    } else {
      void persistProjectStyleOverride(projectId, { mode: 'custom', config: nextConfig })
    }
  }

  const projectStyleSelectValue = (() => {
    const ov = detail?.project.styleOverride ?? null
    if (!ov) return 'inherit'
    if (ov.mode === 'custom') return 'custom'
    return `pack:${ov.packId}`
  })()

  const globalStyleSummary = formatStyleSummary(globalStyleProfile, customStylePacks)

  const projectStyleGroups: SelectGroup<string>[] = useMemo(() => {
    const groups: SelectGroup<string>[] = [
      {
        id: 'inherit',
        label: '默认',
        options: [
          {
            value: 'inherit',
            label: '继承全局',
            description: `跟随全局设置（当前：${globalStyleSummary}）`,
          },
          {
            value: 'custom',
            label: '项目自定义',
            description: '仅为本项目单独配置风格维度',
          },
        ],
      },
      {
        id: 'builtin',
        label: '内置预设',
        options: BUILTIN_STYLE_PRESETS.map((preset) => ({
          value: `pack:${preset.id}`,
          label: preset.name,
          description: preset.description,
        })),
      },
    ]
    if (customStylePacks.length > 0) {
      groups.push({
        id: 'custom-packs',
        label: '我的风格包',
        options: customStylePacks.map((pack) => ({
          value: `pack:custom:${pack.id}`,
          label: pack.name,
          description:
            pack.description.trim() ||
            describeStyleConfigTags(pack.config).join(' · ') ||
            '自定义风格包',
        })),
      })
    }
    return groups
  }, [globalStyleSummary, customStylePacks])

  const handleCreateConversation = async () => {
    if (!detail || creatingConversation) return
    setCreatingConversation(true)
    setError(null)
    try {
      const conv = await api.conversationCreate()
      await client.moveConversation(conv.id, detail.project.id)
      onProjectsChanged?.()
      onOpenConversation(conv.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '新建会话失败。')
    } finally {
      setCreatingConversation(false)
    }
  }

  const handleToggleAssetContext = async (assetId: string, selectedForContext: boolean) => {
    if (!detail) return
    try {
      await client.setAssetSelected(detail.project.id, assetId, selectedForContext)
      setStatusNote(selectedForContext ? '已开启用于对话' : '已关闭用于对话')
      await refreshAll(detail.project.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新资料设置失败。')
    }
  }

  const handleConfirmDetachAsset = async () => {
    if (!detail || !detachAssetId) return
    const target = detachAssetId
    setDetachAssetId(null)
    try {
      await client.detachAsset(detail.project.id, target.id)
      setStatusNote(`已从项目移除「${target.name}」`)
      await refreshAll(detail.project.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '移出资料失败。')
    }
  }

  const handleImportAssets = async (files: File[]) => {
    if (!detail || files.length === 0) return
    setImportingAsset(true)
    setError(null)
    try {
      const validation = validateAttachmentBatch(
        files.map((f) => ({ name: f.name, size: f.size, type: f.type })),
      )
      if (validation.batchError) {
        setError(validation.batchError)
        return
      }
      const acceptedKeys = new Set(validation.accepted.map((f) => `${f.name}:${f.size}`))
      const acceptedFiles = files.filter((f) => acceptedKeys.has(`${f.name}:${f.size}`))
      if (acceptedFiles.length === 0) {
        setError(validation.rejected.map((r) => `${r.name}：${r.reason}`).join('；'))
        return
      }
      const encoded = await Promise.all(
        acceptedFiles.map(async (file) => {
          const buffer = await file.arrayBuffer()
          const bytes = new Uint8Array(buffer)
          let binary = ''
          for (let i = 0; i < bytes.length; i += 0x8000) {
            binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
          }
          return { originalName: file.name, base64Data: btoa(binary), confirmed: true }
        }),
      )
      const result = await api.attachmentImportBytes(encoded, null)
      // 逐条绑定：单条失败不阻断其余资产，失败项汇总提示，已绑定项保留。
      const bindFailures: string[] = []
      for (const asset of result.assets) {
        try {
          await client.attachAsset(detail.project.id, asset.id, null, null, false)
        } catch {
          bindFailures.push(asset.originalName)
        }
      }
      const rejectedNote = result.rejected.map((r) => `${r.name}：${r.reason}`).join('；')
      const failureNote =
        bindFailures.length > 0
          ? `部分资料绑定失败：${bindFailures.join('、')}，可移出后重新添加。`
          : ''
      const combinedNote = [rejectedNote, failureNote].filter(Boolean).join('；')
      if (combinedNote) setError(combinedNote)
      const boundCount = result.assets.length - bindFailures.length
      if (boundCount > 0) {
        setStatusNote(`已添加 ${boundCount} 个资料。`)
      }
      await refreshAll(detail.project.id)
    } catch (err) {
      setError(err instanceof Error ? err.message : '添加资料失败。')
    } finally {
      setImportingAsset(false)
    }
  }

  const handleCopyArtifact = async (
    sourceArtifactId: string,
    sourceVersionId: string | null,
    targetConversationId: string,
  ) => {
    const res = await libraryClient.copyArtifact(
      sourceArtifactId,
      sourceVersionId,
      targetConversationId,
    )
    setStatusNote(`已复制「${res.artifact.title}」`)
    if (detail) await refreshAll(detail.project.id)
  }

  const availableConversationsToAdd = detail
    ? allConversations.filter((c) => c.projectId !== detail.project.id)
    : []

  return (
    <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden bg-surface">
      <aside className="flex w-64 shrink-0 flex-col border-r border-border bg-tonal">
        <div className="flex flex-col gap-2 border-b border-border p-3">
          <div className="flex items-center justify-between gap-2">
            <h1 className="text-module text-foreground">项目</h1>
            <button
              type="button"
              onClick={() => setCreateOpen(true)}
              className={buttonClass('primary', 'sm')}
            >
              <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
              <span>新建</span>
            </button>
          </div>
          <div className="flex items-center gap-2">
            <Switch
              id="projects-include-archived"
              checked={includeArchived}
              onCheckedChange={setIncludeArchived}
            />
            <label htmlFor="projects-include-archived" className="text-xs text-muted-foreground">
              显示已归档
            </label>
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-2">
          {projects.length === 0 ? (
            <p className="px-2.5 py-6 text-xs text-muted-foreground">
              {loadingList ? '正在加载…' : '暂无项目'}
            </p>
          ) : (
            <ul className="flex flex-col gap-0.5">
              {projects.map((summary) => {
                const { project } = summary
                const isDup = duplicateNames.has(project.name)
                const desc = [
                  isDup ? `#${shortProjectId(project.id)}` : null,
                  `${summary.conversationCount} 个会话`,
                  project.archived ? '已归档' : null,
                ]
                  .filter(Boolean)
                  .join(' · ')
                return (
                  <li key={project.id}>
                    <NavItem
                      selected={project.id === selectedId}
                      label={project.name}
                      description={desc}
                      icon={<ProjectIcon name={project.icon} className={iconSize.sm} />}
                      onClick={() => {
                        setSelectedId(project.id)
                        setMoreMenuOpen(false)
                        setHistoryOpen(false)
                        setStatusNote(null)
                      }}
                    />
                  </li>
                )
              })}
            </ul>
          )}
        </div>
      </aside>

      <section className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
        {!selectedId || !detail ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-2 p-8 text-center">
            <p className="text-sm text-muted-foreground">
              {loadingDetail ? '正在加载…' : '选择一个项目'}
            </p>
            {error && (
              <p role="alert" className="text-xs text-danger">
                {error}
              </p>
            )}
          </div>
        ) : (
          <>
            <header className="flex shrink-0 flex-col gap-3 border-b border-border px-5 pt-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <ProjectIcon
                      name={detail.project.icon}
                      className={cn(iconSize.md, 'shrink-0 text-muted-foreground')}
                    />
                    <h2 className="truncate text-subtitle text-foreground">
                      {detail.project.name}
                    </h2>
                    {detail.project.archived && (
                      <span className="inline-flex items-center rounded-control bg-warning-soft px-1.5 py-0.5 text-xs font-medium text-warning">
                        已归档
                      </span>
                    )}
                  </div>
                  {detail.project.description && (
                    <p className="mt-1 text-xs text-muted-foreground select-text">
                      {detail.project.description}
                    </p>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    disabled={creatingConversation}
                    onClick={() => void handleCreateConversation()}
                    className={buttonClass('primary', 'sm')}
                  >
                    <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
                    <span>{creatingConversation ? '创建中…' : '新建会话'}</span>
                  </button>
                  <div ref={moreMenuRef} className="relative">
                    <button
                      type="button"
                      aria-label="项目操作"
                      aria-haspopup="menu"
                      aria-expanded={moreMenuOpen}
                      onClick={() => setMoreMenuOpen((prev) => !prev)}
                      className={cn(
                        'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
                        controlSquare.sm,
                      )}
                    >
                      <DotsThreeIcon weight="bold" className={iconSize.md} aria-hidden="true" />
                    </button>
                    <AnimatedPopoverMenu
                      open={moreMenuOpen}
                      placement="bottom"
                      role="menu"
                      aria-label="项目操作"
                      className={cn(FLOATING_MENU_PANEL, 'absolute right-0 z-dropdown mt-1 w-40')}
                    >
                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setMoreMenuOpen(false)
                          setRenameOpen(true)
                        }}
                        className={cn(MENU_OPTION_BASE, MENU_OPTION_IDLE, 'hover:bg-tonal-hover')}
                      >
                        <PencilSimpleIcon className={iconSize.sm} aria-hidden="true" />
                        <span>重命名</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setMoreMenuOpen(false)
                          void handleToggleArchived()
                        }}
                        className={cn(MENU_OPTION_BASE, MENU_OPTION_IDLE, 'hover:bg-tonal-hover')}
                      >
                        <ArchiveIcon className={iconSize.sm} aria-hidden="true" />
                        <span>{detail.project.archived ? '取消归档' : '归档'}</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setMoreMenuOpen(false)
                          void handleRequestDelete()
                        }}
                        className={cn(MENU_OPTION_BASE, 'text-danger hover:bg-danger-soft')}
                      >
                        <TrashIcon className={iconSize.sm} aria-hidden="true" />
                        <span>删除项目</span>
                      </button>
                    </AnimatedPopoverMenu>
                  </div>
                </div>
              </div>

              <div
                role="tablist"
                aria-label="项目内容视图"
                className="-mb-px flex items-center gap-5"
              >
                {(
                  [
                    { value: 'conversations', label: '会话' },
                    { value: 'artifacts', label: '作品' },
                    { value: 'assets', label: '资料' },
                    { value: 'instructions', label: '指令与风格' },
                  ] as const
                ).map((item) => {
                  const selected = tab === item.value
                  return (
                    <button
                      key={item.value}
                      type="button"
                      role="tab"
                      aria-selected={selected}
                      onClick={() => setTab(item.value)}
                      className={cn(
                        'relative pb-2.5 text-sm font-medium motion-press',
                        selected
                          ? 'text-foreground'
                          : 'text-muted-foreground hover:text-foreground',
                      )}
                    >
                      <span>{item.label}</span>
                      {selected && (
                        <motion.span
                          layoutId="project-tab-underline"
                          transition={SPRING_SNAPPY}
                          aria-hidden="true"
                          className="absolute right-0 bottom-0 left-0 h-0.5 rounded-pill bg-foreground"
                        />
                      )}
                    </button>
                  )
                })}
              </div>

              {statusNote && (
                <p role="status" className="pb-2 text-xs text-success">
                  {statusNote}
                </p>
              )}
              {error && (
                <p role="alert" className="pb-2 text-xs text-danger">
                  {error}
                </p>
              )}
            </header>

            <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={tab}
                  variants={viewFadeVariants}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                >
                  {tab === 'conversations' && (
                <div className="flex flex-col gap-3">
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="min-w-52 flex-1">
                      <Select<string>
                        aria-label="选择要移入的会话"
                        value={convToMoveIn}
                        onChange={setConvToMoveIn}
                        placeholder={
                          availableConversationsToAdd.length === 0
                            ? '没有其他可移入的会话'
                            : '选择已有会话移入本项目…'
                        }
                        disabled={availableConversationsToAdd.length === 0}
                        options={availableConversationsToAdd.map((c) => ({
                          value: c.id,
                          label: c.title,
                          description: c.projectId ? '将从原项目迁移' : '独立会话',
                        }))}
                        variant="compact"
                        menuWidth="auto"
                      />
                    </div>
                    <button
                      type="button"
                      disabled={!convToMoveIn}
                      onClick={() => void handleMoveConversation(convToMoveIn, detail.project.id)}
                      className={buttonClass('tonal', 'sm')}
                    >
                      移入项目
                    </button>
                  </div>

                  {detail.conversations.length === 0 ? (
                    <p className="py-8 text-sm text-muted-foreground">本项目暂无会话。</p>
                  ) : (
                    <ul className="divide-y divide-border">
                      {detail.conversations.map((conv) => (
                        <li
                          key={conv.id}
                          className="flex flex-wrap items-center justify-between gap-2 py-2.5"
                        >
                          <div className="flex min-w-0 items-center gap-2">
                            <ChatCircleIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                            <span className="truncate text-sm text-foreground">{conv.title}</span>
                            <span className="text-xs text-muted-foreground">
                              {formatShortTimestamp(conv.updatedAt)}
                            </span>
                          </div>
                          <div className="flex shrink-0 items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() => void handleMoveConversation(conv.id, null)}
                              className={buttonClass('ghost', 'sm')}
                            >
                              移出为独立
                            </button>
                            <button
                              type="button"
                              onClick={() => onOpenConversation(conv.id)}
                              className={buttonClass('tonal', 'sm')}
                            >
                              <ArrowSquareOutIcon className={iconSize.xs} aria-hidden="true" />
                              <span>打开</span>
                            </button>
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}

              {tab === 'artifacts' && (
                <div>
                  {detail.artifacts.length === 0 ? (
                    <p className="py-8 text-sm text-muted-foreground">暂无作品</p>
                  ) : (
                    <ul className="divide-y divide-border">
                      {detail.artifacts.map((art) => (
                        <li
                          key={art.artifactId}
                          className="flex flex-wrap items-center justify-between gap-2 py-2.5"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-2">
                              <FileTextIcon className={cn(iconSize.sm, 'shrink-0 text-muted-foreground')} aria-hidden="true" />
                              <span className="truncate text-sm font-medium text-foreground">
                                {art.title}
                              </span>
                              <span className="inline-flex items-center rounded-control bg-tonal px-1.5 py-0.5 text-xs text-muted-foreground">
                                {artifactTypeLabel(art.type)}
                              </span>
                            </div>
                            <p className="mt-0.5 text-xs text-muted-foreground">
                              {art.conversationTitle} · {formatShortTimestamp(art.updatedAt)}
                            </p>
                          </div>
                          <div className="flex shrink-0 items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() =>
                                setCopyTarget({
                                  artifactId: art.artifactId,
                                  versionId: art.currentVersionId,
                                  versionNumber: art.versionCount,
                                  title: art.title,
                                  sourceConversationId: art.conversationId,
                                  sourceConversationTitle: art.conversationTitle,
                                  sourceProjectName: detail.project.name,
                                })
                              }
                              className={buttonClass('ghost', 'sm')}
                            >
                              <CopyIcon className={iconSize.xs} aria-hidden="true" />
                              <span>复制</span>
                            </button>
                            <button
                              type="button"
                              onClick={() =>
                                onOpenArtifact(
                                  art.conversationId,
                                  art.artifactId,
                                  art.currentVersionId,
                                )
                              }
                              className={buttonClass('tonal', 'sm')}
                            >
                              <ArrowSquareOutIcon className={iconSize.xs} aria-hidden="true" />
                              <span>打开</span>
                            </button>
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}

              {tab === 'assets' && (
                <div className="flex flex-col gap-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <p className="text-xs text-muted-foreground">
                      开启「用于对话」的资料仅在本项目会话中发送
                    </p>
                    <button
                      type="button"
                      disabled={importingAsset}
                      onClick={() => assetInputRef.current?.click()}
                      className={buttonClass('tonal', 'sm')}
                    >
                      <PlusIcon className={iconSize.xs} aria-hidden="true" />
                      <span>{importingAsset ? '导入中…' : '添加资料'}</span>
                    </button>
                    <input
                      ref={assetInputRef}
                      type="file"
                      multiple
                      accept={ACCEPTED_INPUT_EXTENSIONS}
                      className="hidden"
                      onChange={(e) => {
                        const list = e.currentTarget.files ? Array.from(e.currentTarget.files) : []
                        e.currentTarget.value = ''
                        if (list.length > 0) void handleImportAssets(list)
                      }}
                    />
                  </div>
                  <ProjectAssetList
                    bindings={detail.assets}
                    loading={loadingDetail}
                    onToggleContext={(assetId, selected) =>
                      void handleToggleAssetContext(assetId, selected)
                    }
                    onDetach={(binding) =>
                      setDetachAssetId({ id: binding.asset.id, name: binding.displayName })
                    }
                  />
                </div>
              )}

              {tab === 'instructions' && (
                <div className="flex flex-col gap-5">
                  <section aria-label="项目风格" className="flex flex-col gap-3">
                    <div className="settings-card">
                      <PreferenceRow
                        title="项目风格"
                        description="仅作用于本项目内的会话，覆盖全局风格设置"
                      >
                        <Select<string>
                          id="project-style-override"
                          aria-label="项目风格"
                          disabled={savingStyle}
                          value={projectStyleSelectValue}
                          onChange={handleProjectStyleSelect}
                          groups={projectStyleGroups}
                          variant="field"
                          menuWidth="auto"
                          align="end"
                          className="w-52"
                        />
                      </PreferenceRow>
                    </div>

                    {detail.project.styleOverride?.mode === 'pack' && (() => {
                      const resolved = resolveProjectStyleConfig(
                        detail.project.styleOverride,
                        globalStyleProfile,
                        customStylePacks,
                      )
                      const tags = describeStyleConfigTags(resolved.config)
                      return (
                        <div className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-border bg-tonal/45 px-3 py-2 text-xs">
                          <div className="min-w-0 flex-1 text-muted-foreground">
                            <span>{tags.length > 0 ? tags.join(' · ') : '默认平衡'}</span>
                            {resolved.config.extraNote.trim() && (
                              <p className="mt-1 truncate text-muted-foreground">
                                补充说明：{resolved.config.extraNote.trim()}
                              </p>
                            )}
                          </div>
                          <button
                            type="button"
                            disabled={savingStyle}
                            onClick={() => handleProjectStyleSelect('custom')}
                            className={buttonClass('ghost', 'sm')}
                          >
                            改为自定义微调
                          </button>
                        </div>
                      )
                    })()}

                    {detail.project.styleOverride?.mode === 'custom' && (
                      <div className="flex flex-col gap-3">
                        <StyleConfigFields
                          config={customStyleDraft ?? detail.project.styleOverride.config}
                          onChange={handleProjectCustomConfigChange}
                          idPrefix="project-style"
                          showExtraNote
                        />
                        <div className="flex justify-end">
                          <button
                            type="button"
                            disabled={savingStyle}
                            onClick={() => handleProjectStyleSelect('inherit')}
                            className={buttonClass('ghost', 'sm')}
                          >
                            恢复继承全局
                          </button>
                        </div>
                      </div>
                    )}
                  </section>

                  <div className="flex flex-col gap-4 border-t border-border pt-4">
                  <Field label="项目指令" htmlFor="project-instructions-editor">
                    <textarea
                      id="project-instructions-editor"
                      value={instructionDraft}
                      onChange={(e) => setInstructionDraft(e.target.value)}
                      maxLength={64_000}
                      rows={6}
                      placeholder="输入仅适用于本项目的指令"
                      className={cn(inputClass, 'h-auto resize-y py-2 select-text')}
                    />
                  </Field>
                  <div className="flex justify-end">
                    <button
                      type="button"
                      disabled={savingInstructions}
                      onClick={() => void handleSaveInstructions()}
                      className={buttonClass('primary', 'sm')}
                    >
                      {savingInstructions ? '保存中…' : '保存'}
                    </button>
                  </div>

                  {detail.instructionHistory.length > 0 && (
                    <div className="border-t border-border pt-3">
                      <button
                        type="button"
                        onClick={() => setHistoryOpen((prev) => !prev)}
                        aria-expanded={historyOpen}
                        className="inline-flex items-center gap-1 text-xs text-muted-foreground motion-press hover:text-foreground"
                      >
                        {historyOpen ? (
                          <CaretDownIcon className={iconSize.xs} aria-hidden="true" />
                        ) : (
                          <CaretRightIcon className={iconSize.xs} aria-hidden="true" />
                        )}
                        <span>历史记录</span>
                      </button>
                      {historyOpen && (
                        <ul className="mt-2 divide-y divide-border">
                          {detail.instructionHistory.map((rev) => (
                            <li key={rev.id} className="py-2.5">
                              <div className="flex items-center gap-2 text-xs text-muted-foreground">
                                <span>{formatShortTimestamp(rev.createdAt)}</span>
                                {rev.id === detail.project.currentInstructionRevisionId && (
                                  <span className="inline-flex items-center rounded-control bg-info-soft px-1.5 py-0.5 text-xs font-medium text-info">
                                    当前
                                  </span>
                                )}
                              </div>
                              <p className="mt-1 whitespace-pre-wrap text-xs text-foreground select-text">
                                {rev.content || '（空指令）'}
                              </p>
                            </li>
                          ))}
                        </ul>
                      )}
                    </div>
                  )}
                  </div>
                </div>
              )}
                </motion.div>
              </AnimatePresence>
            </div>
          </>
        )}
      </section>

      <ProjectFormDialog
        open={createOpen}
        mode="create"
        initialName=""
        initialDescription=""
        initialInstructions=""
        initialIcon="folder"
        onCancel={() => setCreateOpen(false)}
        onSubmit={handleCreate}
      />

      <ProjectFormDialog
        open={renameOpen && !!detail}
        mode="edit"
        initialName={detail?.project.name ?? ''}
        initialDescription={detail?.project.description ?? ''}
        initialInstructions=""
        initialIcon={detail?.project.icon ?? 'folder'}
        onCancel={() => setRenameOpen(false)}
        onSubmit={(name, desc, _instructions, icon) => handleRename(name, desc, icon)}
      />

      <ConfirmDialog
        open={!!deleteImpact}
        title="移除项目？"
        description={
          deleteImpact
            ? `「${deleteImpact.name}」包含 ${deleteImpact.conversationCount} 个会话、${deleteImpact.artifactCount} 件作品和 ${deleteImpact.assetCount} 条资料绑定。移除项目仅解除归属，会话将转为独立会话，不会删除任何会话、作品或源文件。`
            : undefined
        }
        confirmLabel="确认移除项目"
        onCancel={() => setDeleteImpact(null)}
        onConfirm={() => void handleConfirmDelete()}
      />

      <ConfirmDialog
        open={!!detachAssetId}
        title="移出项目资料？"
        description={
          detachAssetId
            ? `仅解除「${detachAssetId.name}」与当前项目的绑定，不会删除源文件或历史消息中的引用。`
            : undefined
        }
        confirmLabel="确认移出"
        onCancel={() => setDetachAssetId(null)}
        onConfirm={() => void handleConfirmDetachAsset()}
      />

      <CopyArtifactDialog
        target={copyTarget}
        conversations={allConversations}
        defaultTargetConversationId={activeConversationId}
        onCancel={() => setCopyTarget(null)}
        onConfirm={handleCopyArtifact}
      />
    </div>
  )
}

function ProjectFormDialog({
  open,
  mode,
  initialName,
  initialDescription,
  initialInstructions,
  initialIcon,
  onCancel,
  onSubmit,
}: {
  open: boolean
  mode: 'create' | 'edit'
  initialName: string
  initialDescription: string
  initialInstructions: string
  initialIcon: string
  onCancel: () => void
  onSubmit: (name: string, description: string, instructions: string, icon: string) => Promise<void>
}) {
  const [name, setName] = useState(initialName)
  const [description, setDescription] = useState(initialDescription)
  const [instructions, setInstructions] = useState(initialInstructions)
  const [icon, setIcon] = useState(initialIcon || 'folder')
  const [selectedTemplateId, setSelectedTemplateId] = useState('blank')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!open) return
    setName(initialName)
    setDescription(initialDescription)
    setInstructions(initialInstructions)
    setIcon(initialIcon || 'folder')
    setSelectedTemplateId('blank')
    setError(null)
    setSaving(false)
  }, [open, initialName, initialDescription, initialInstructions, initialIcon])

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        onCancel()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [open, onCancel])

  const applyTemplate = (templateId: string) => {
    const tpl = PROJECT_TEMPLATES.find((item) => item.id === templateId)
    if (!tpl) return
    setSelectedTemplateId(tpl.id)
    setIcon(tpl.icon)
    if (tpl.id === 'blank') {
      setName('')
      setDescription('')
      setInstructions('')
    } else {
      setName(tpl.suggestedName)
      setDescription(tpl.description)
      setInstructions(tpl.instructions)
    }
    setError(null)
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!name.trim()) {
      setError('项目名称不能为空')
      return
    }
    if (saving) return
    setSaving(true)
    setError(null)
    try {
      await onSubmit(name.trim(), description, instructions, icon)
    } catch (err) {
      setError(err instanceof Error ? err.message : '操作失败')
      setSaving(false)
    }
  }

  return (
    <AnimatedModalShell open={open} onBackdropClick={onCancel}>
      <motion.form
        role="dialog"
        aria-modal="true"
        aria-label={mode === 'create' ? '新建项目' : '编辑项目'}
        variants={dialogPanelVariants}
        onSubmit={(e) => void submit(e)}
        className="relative flex max-h-[88vh] w-full max-w-dialog-wide flex-col gap-4 overflow-y-auto rounded-panel border border-border bg-surface p-5 shadow-modal"
      >
        <h2 className="text-subtitle">{mode === 'create' ? '新建项目' : '编辑项目'}</h2>

        {mode === 'create' && (
          <div className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-muted-foreground">快捷模板（可选）</span>
            <div className="flex flex-wrap gap-1.5">
              {PROJECT_TEMPLATES.map((tpl) => {
                const active = selectedTemplateId === tpl.id
                return (
                  <button
                    key={tpl.id}
                    type="button"
                    onClick={() => applyTemplate(tpl.id)}
                    className={cn(
                      'inline-flex h-(--control-xs) items-center gap-1.5 rounded-control px-2.5 text-xs motion-press',
                      active
                        ? 'bg-tonal-selected font-medium text-foreground'
                        : 'bg-tonal text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                    )}
                  >
                    <ProjectIcon name={tpl.icon} className={iconSize.xs} />
                    <span>{tpl.label}</span>
                  </button>
                )
              })}
            </div>
          </div>
        )}

        <div className="flex flex-col gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">项目图标</span>
          <div role="radiogroup" aria-label="选择项目图标" className="flex flex-wrap gap-1.5">
            {PROJECT_ICON_OPTIONS.map((opt) => {
              const selected = icon === opt.id
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  aria-label={opt.label}
                  title={opt.label}
                  onClick={() => setIcon(opt.id)}
                  className={cn(
                    'inline-flex items-center justify-center rounded-control motion-press',
                    controlSquare.sm,
                    selected
                      ? 'bg-tonal-selected text-foreground'
                      : 'text-muted-foreground hover:bg-tonal-hover hover:text-foreground',
                  )}
                >
                  <ProjectIcon name={opt.id} className={iconSize.sm} />
                </button>
              )
            })}
          </div>
        </div>

        <Field label="项目名称" htmlFor="project-form-name" error={error}>
          <input
            id="project-form-name"
            value={name}
            maxLength={120}
            onChange={(e) => setName(e.target.value)}
            placeholder="输入项目名称"
            className={cn(inputClass, 'select-text')}
          />
        </Field>
        <Field label="简介（可选）" htmlFor="project-form-desc">
          <input
            id="project-form-desc"
            value={description}
            maxLength={2_000}
            onChange={(e) => setDescription(e.target.value)}
            placeholder="简要说明项目背景"
            className={cn(inputClass, 'select-text')}
          />
        </Field>
        {mode === 'create' && (
          <Field label="项目指令（可选）" htmlFor="project-form-instructions">
            <textarea
              id="project-form-instructions"
              value={instructions}
              maxLength={64_000}
              rows={4}
              onChange={(e) => setInstructions(e.target.value)}
              className={cn(inputClass, 'h-auto resize-y py-2 select-text')}
            />
          </Field>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={onCancel} className={buttonClass('tonal', 'sm')}>
            取消
          </button>
          <button type="submit" disabled={saving} className={buttonClass('primary', 'sm')}>
            {saving ? '保存中…' : mode === 'create' ? '创建项目' : '保存'}
          </button>
        </div>
      </motion.form>
    </AnimatedModalShell>
  )
}
