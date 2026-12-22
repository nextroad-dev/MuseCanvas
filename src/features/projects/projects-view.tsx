import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import {
  ArchiveIcon,
  ArrowLeftIcon,
  ArrowSquareOutIcon,
  CaretDownIcon,
  CaretRightIcon,
  ChatCircleIcon,
  CopyIcon,
  DotsThreeIcon,
  FolderSimpleIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
} from '@/components/icons/muse'
import { Badge } from '@/components/ui/badge'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell, AnimatedPopoverMenu } from '@/components/ui/motion-primitives'
import { PreferenceRow } from '@/components/ui/preference-row'
import { Select, type SelectGroup } from '@/components/ui/select'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
  MENU_OPTION_IDLE,
} from '@/components/ui/selection-classes'
import { controlSquare, iconSize } from '@/components/ui/size'
import { Switch } from '@/components/ui/switch'
import { ArtifactTypeGlyph } from '@/features/artifact/icon-map'
import { api } from '@/lib/backend'
import { cn } from '@/lib/cn'
import { dialogPanelVariants, SPRING_SNAPPY, viewFadeVariants } from '@/lib/motion'
import type {
  Conversation,
  Project,
  ProjectDeleteImpact,
  ProjectDetail,
  ProjectStyleOverride,
  ProjectSummary,
  StyleConfig,
} from '@/lib/contract'
import { createConversation, useStore } from '@/state/store'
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
import { ProjectBoardView } from './board'
import { ProjectBrandPanel } from './brand'
import { ProjectWorkflowPanel } from './workflow'
import {
  DependencyImpactPanel,
  resolveImpactVersionPair,
  type ImpactVersionOption,
} from './impact'
import { ProjectTransferPanel } from './transfer'
import { createBoardSelectionConversation } from './project-conversation'
import type { DependencyImpactPreview } from '@/lib/contract'

type ProjectTab =
  | 'conversations'
  | 'artifacts'
  | 'assets'
  | 'instructions'
  | 'board'
  | 'brand'
  | 'workflow'
  | 'impact'
  | 'transfer'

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
  const [editingProject, setEditingProject] = useState<Project | null>(null)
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
  const [cardMenuProjectId, setCardMenuProjectId] = useState<string | null>(null)
  const [importingAsset, setImportingAsset] = useState(false)
  const [impactArtifactId, setImpactArtifactId] = useState<string>('')
  const [impactPreview, setImpactPreview] = useState<DependencyImpactPreview | null>(null)
  const [impactVersions, setImpactVersions] = useState<ImpactVersionOption[]>([])
  const [impactFromVersion, setImpactFromVersion] = useState('')
  const [impactToVersion, setImpactToVersion] = useState('')
  const [impactLoadingVersions, setImpactLoadingVersions] = useState(false)
  const [impactBusy, setImpactBusy] = useState(false)
  const impactSeqRef = useRef(0)
  const detailProjectIdRef = useRef<string | null>(null)
  detailProjectIdRef.current = detail?.project.id ?? null
  const detailArtifactsRef = useRef<ProjectDetail['artifacts']>([])
  detailArtifactsRef.current = detail?.artifacts ?? []
  const assetInputRef = useRef<HTMLInputElement | null>(null)
  const moreMenuRef = useRef<HTMLDivElement | null>(null)
  const activeCardMenuRef = useRef<HTMLDivElement | null>(null)

  // Project switch invalidates any in-flight impact analysis and clears previous selections.
  useEffect(() => {
    impactSeqRef.current += 1
    setImpactArtifactId('')
    setImpactPreview(null)
    setImpactVersions([])
    setImpactFromVersion('')
    setImpactToVersion('')
    setImpactLoadingVersions(false)
    setImpactBusy(false)
  }, [detail?.project.id])

  const loadImpactVersions = async (artifactId: string, projectId: string | null) => {
    const seq = ++impactSeqRef.current
    setImpactArtifactId(artifactId)
    setImpactPreview(null)
    setImpactVersions([])
    setImpactFromVersion('')
    setImpactToVersion('')
    if (!artifactId) {
      setImpactLoadingVersions(false)
      return
    }
    setImpactLoadingVersions(true)
    try {
      const history = await api.artifactHistory(artifactId)
      if (seq !== impactSeqRef.current || detailProjectIdRef.current !== projectId) return
      const currentVersionId =
        detailArtifactsRef.current.find((item) => item.artifactId === artifactId)?.currentVersionId ?? null
      const pair = resolveImpactVersionPair(
        history.map((version) => ({ id: version.id, versionNumber: version.versionNumber })),
        currentVersionId,
      )
      setImpactVersions(pair.versions)
      setImpactFromVersion(pair.fromVersion)
      setImpactToVersion(pair.toVersion)
    } catch (err) {
      if (seq === impactSeqRef.current && detailProjectIdRef.current === projectId) {
        setError(err instanceof Error ? err.message : '加载作品版本历史失败')
      }
    } finally {
      if (seq === impactSeqRef.current) setImpactLoadingVersions(false)
    }
  }

  const handleAnalyzeImpact = async () => {
    if (impactBusy) return
    const projectId = detail?.project.id ?? null
    const artifacts = detailArtifactsRef.current
    const chosen =
      artifacts.find((a) => a.artifactId === impactArtifactId) ?? artifacts[0]
    if (!chosen) return
    if (!impactFromVersion || !impactToVersion) {
      setError('请先选择真实的起始版本与目标版本后再分析依赖影响')
      return
    }
    if (impactFromVersion === impactToVersion) {
      setError('起始版本与目标版本不能相同，请选择两个不同版本')
      return
    }
    const seq = ++impactSeqRef.current
    setImpactBusy(true)
    setError(null)
    try {
      const preview = await api.artifactDependencyImpact(
        chosen.artifactId,
        impactFromVersion,
        impactToVersion,
      )
      if (seq !== impactSeqRef.current || detailProjectIdRef.current !== projectId) return
      setImpactPreview(preview)
    } catch (err) {
      if (seq === impactSeqRef.current && detailProjectIdRef.current === projectId) {
        setError(err instanceof Error ? err.message : '分析依赖影响失败')
      }
    } finally {
      if (seq === impactSeqRef.current) setImpactBusy(false)
    }
  }

  useEffect(() => {
    if (tab !== 'impact') return
    const artifacts = detailArtifactsRef.current
    if (artifacts.length === 0) return
    if (impactArtifactId && artifacts.some((item) => item.artifactId === impactArtifactId)) return
    const first = artifacts[0]
    if (first) void loadImpactVersions(first.artifactId, detail?.project.id ?? null)
  }, [tab, detail?.project.id, detail?.artifacts.length, impactArtifactId])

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

  useEffect(() => {
    if (!cardMenuProjectId) return
    const onPointerDown = (e: PointerEvent) => {
      if (activeCardMenuRef.current && !activeCardMenuRef.current.contains(e.target as Node)) {
        setCardMenuProjectId(null)
      }
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        setCardMenuProjectId(null)
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown, true)
    }
  }, [cardMenuProjectId])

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

  const handleBackToList = () => {
    setSelectedId(null)
    setMoreMenuOpen(false)
    setCardMenuProjectId(null)
    setHistoryOpen(false)
    setStatusNote(null)
    setError(null)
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
    if (!editingProject) return
    const target = editingProject
    await client.rename(target.id, name)
    if (description !== target.description) {
      await client.updateDescription(target.id, description)
    }
    if (icon && icon !== target.icon) {
      await client.updateIcon(target.id, icon)
    }
    setEditingProject(null)
    setStatusNote(`已更新项目「${name}」信息。`)
    await refreshAll(selectedId === target.id ? target.id : selectedId)
  }

  const handleToggleArchived = async (target: Project) => {
    const nextArchived = !target.archived
    try {
      await client.setArchived(target.id, nextArchived)
      setStatusNote(nextArchived ? '项目已归档，仍可随时查看与恢复。' : '项目已取消归档。')
      await refreshAll(selectedId === target.id ? target.id : selectedId)
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新归档状态失败。')
    }
  }

  const handleRequestDelete = async (projectId: string) => {
    try {
      const impact = await client.deleteImpact(projectId)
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
      if (selectedId === id) {
        setSelectedId(null)
      }
      await refreshAll(selectedId === id ? null : selectedId)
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
      // F01: create through the store so the sidebar and project lists include the new conversation.
      const conv = await createConversation(undefined, detail.project.id)
      if (!conv) {
        setError('新建会话失败。')
        return
      }
      await refreshAll(detail.project.id)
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
    <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-workspace-panel">
      <div className="mx-auto flex min-h-full w-full max-w-workspace-wide flex-col px-7 py-8">
        {!selectedId ? (
          <>
            <header className="flex shrink-0 flex-col gap-3 pb-6">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <h1 className="text-section text-foreground">项目</h1>
                <div className="flex flex-wrap items-center gap-4">
                  <div className="flex items-center gap-2">
                    <Switch
                      id="projects-include-archived"
                      checked={includeArchived}
                      onCheckedChange={setIncludeArchived}
                    />
                    <label
                      htmlFor="projects-include-archived"
                      className="text-xs text-muted-foreground"
                    >
                      显示已归档
                    </label>
                  </div>
                  <button
                    type="button"
                    onClick={() => setCreateOpen(true)}
                    className={buttonClass('primary', 'sm')}
                  >
                    <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
                    <span>新建项目</span>
                  </button>
                </div>
              </div>

              {statusNote && (
                <p role="status" className="text-xs text-success">
                  {statusNote}
                </p>
              )}
              {error && (
                <p role="alert" className="text-xs text-danger">
                  {error}
                </p>
              )}
            </header>

            <div className="flex min-h-0 flex-1 flex-col">
              {projects.length === 0 ? (
                loadingList ? (
                  <div className="flex flex-1 items-center justify-center py-16">
                    <p className="text-sm text-muted-foreground">正在加载…</p>
                  </div>
                ) : (
                  <div className="flex flex-1 flex-col items-center justify-center gap-4 py-16 text-center">
                    <span className="inline-flex rounded-panel border border-border/60 bg-tonal/65 p-4 text-muted-foreground">
                      <FolderSimpleIcon className="h-(--icon-xl) w-(--icon-xl)" aria-hidden="true" />
                    </span>
                    <div className="flex max-w-sm flex-col gap-1.5">
                      <h2 className="text-module text-foreground">暂无项目</h2>
                      <p className="text-sm text-muted-foreground">
                        创建项目，将相关的会话、上下文与作品集中管理
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={() => setCreateOpen(true)}
                      className={buttonClass('primary', 'md', 'mt-1')}
                    >
                      <PlusIcon weight="bold" className={iconSize.xs} aria-hidden="true" />
                      <span>新建第一个项目</span>
                    </button>
                  </div>
                )
              ) : (
                <ul className="grid grid-cols-[repeat(auto-fill,minmax(260px,1fr))] gap-4">
                  {projects.map((summary) => {
                    const { project } = summary
                    const isDup = duplicateNames.has(project.name)
                    const menuOpen = cardMenuProjectId === project.id
                    return (
                      <li
                        key={project.id}
                        className="group relative flex flex-col justify-between gap-4 rounded-panel border border-border/75 bg-surface p-4 shadow-soft transition-colors hover:border-border-control/45 hover:bg-surface-hover focus-within:border-border-control/45"
                      >
                        <button
                          type="button"
                          onClick={() => {
                            setSelectedId(project.id)
                            setCardMenuProjectId(null)
                            setMoreMenuOpen(false)
                            setHistoryOpen(false)
                            setStatusNote(null)
                          }}
                          className="flex min-w-0 flex-1 flex-col text-left outline-none after:absolute after:inset-0 after:rounded-panel"
                        >
                          <div className="flex min-w-0 items-center gap-3 pr-8">
                            <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-foreground">
                              <ProjectIcon name={project.icon} className={iconSize.sm} />
                            </span>
                            <div className="flex min-w-0 flex-1 flex-col gap-1">
                              <div className="flex min-w-0 items-center gap-1.5">
                                <span className="truncate text-sm font-medium text-foreground select-text">
                                  {project.name}
                                </span>
                                {isDup && (
                                  <span className="shrink-0 font-mono text-xs text-muted-foreground">
                                    #{shortProjectId(project.id)}
                                  </span>
                                )}
                                {project.archived && (
                                  <Badge variant="warning" className="shrink-0">
                                    已归档
                                  </Badge>
                                )}
                              </div>
                            </div>
                          </div>
                          {project.description && (
                            <p className="mt-3 line-clamp-2 text-xs text-muted-foreground select-text">
                              {project.description}
                            </p>
                          )}
                        </button>

                        <div
                          ref={menuOpen ? activeCardMenuRef : undefined}
                          data-visible={menuOpen ? 'true' : undefined}
                          className="row-hover-actions absolute top-3 right-3 z-10"
                        >
                          <button
                            type="button"
                            aria-label={`项目「${project.name}」操作`}
                            aria-haspopup="menu"
                            aria-expanded={menuOpen}
                            onClick={(e) => {
                              e.stopPropagation()
                              setCardMenuProjectId((prev) =>
                                prev === project.id ? null : project.id,
                              )
                            }}
                            className={cn(
                              'inline-flex items-center justify-center rounded-control text-muted-foreground motion-press hover:bg-tonal-hover hover:text-foreground',
                              controlSquare.xs,
                            )}
                          >
                            <DotsThreeIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
                          </button>
                          <AnimatedPopoverMenu
                            open={menuOpen}
                            placement="bottom"
                            role="menu"
                            aria-label={`项目「${project.name}」操作`}
                            className={cn(FLOATING_MENU_PANEL, 'absolute right-0 z-dropdown mt-1 w-40')}
                          >
                            <button
                              type="button"
                              role="menuitem"
                              onClick={() => {
                                setCardMenuProjectId(null)
                                setEditingProject(project)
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
                                setCardMenuProjectId(null)
                                void handleToggleArchived(project)
                              }}
                              className={cn(MENU_OPTION_BASE, MENU_OPTION_IDLE, 'hover:bg-tonal-hover')}
                            >
                              <ArchiveIcon className={iconSize.sm} aria-hidden="true" />
                              <span>{project.archived ? '取消归档' : '归档'}</span>
                            </button>
                            <button
                              type="button"
                              role="menuitem"
                              onClick={() => {
                                setCardMenuProjectId(null)
                                void handleRequestDelete(project.id)
                              }}
                              className={cn(MENU_OPTION_BASE, 'text-danger hover:bg-danger-soft')}
                            >
                              <TrashIcon className={iconSize.sm} aria-hidden="true" />
                              <span>删除项目</span>
                            </button>
                          </AnimatedPopoverMenu>
                        </div>

                        <div className="flex items-center justify-between gap-2 border-t border-border/50 pt-3 text-xs text-muted-foreground">
                          <span className="truncate">
                            {summary.conversationCount} 个会话 · {summary.artifactCount} 件作品
                          </span>
                          <span className="shrink-0 tabular-nums">
                            {formatShortTimestamp(project.updatedAt)}
                          </span>
                        </div>
                      </li>
                    )
                  })}
                </ul>
              )}
            </div>
          </>
        ) : (
          <>
            <div className="shrink-0 pb-4">
              <button
                type="button"
                onClick={handleBackToList}
                className={cn(buttonClass('ghost', 'sm'), '-ml-2.5')}
              >
                <ArrowLeftIcon className={iconSize.sm} aria-hidden="true" />
                <span>返回项目列表</span>
              </button>
            </div>

            {!detail ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-3 py-16 text-center">
                <p className="text-sm text-muted-foreground">
                  {loadingDetail ? '正在加载…' : '未能加载该项目'}
                </p>
                {error && (
                  <p role="alert" className="text-xs text-danger">
                    {error}
                  </p>
                )}
                {!loadingDetail && (
                  <button
                    type="button"
                    onClick={handleBackToList}
                    className={buttonClass('tonal', 'sm')}
                  >
                    返回项目列表
                  </button>
                )}
              </div>
            ) : (
              <>
                <header className="flex shrink-0 flex-col gap-4 border-b border-border/70">
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="flex min-w-0 flex-1 items-start gap-3">
                      <span className="artifact-card-badge mt-0.5 flex shrink-0 items-center justify-center rounded-popover bg-tonal text-foreground">
                        <ProjectIcon name={detail.project.icon} className={iconSize.md} />
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <h1 className="truncate text-section text-foreground">
                            {detail.project.name}
                          </h1>
                          {detail.project.archived && <Badge variant="warning">已归档</Badge>}
                        </div>
                        {detail.project.description && (
                          <p className="mt-1 text-xs text-muted-foreground select-text">
                            {detail.project.description}
                          </p>
                        )}
                      </div>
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
                              setEditingProject(detail.project)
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
                              void handleToggleArchived(detail.project)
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
                              void handleRequestDelete(detail.project.id)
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
                    className="-mb-px flex flex-wrap items-center gap-4"
                  >
                    {(
                      [
                        { value: 'conversations', label: '会话' },
                        { value: 'artifacts', label: '作品' },
                        { value: 'assets', label: '资料' },
                        { value: 'instructions', label: '指令与风格' },
                        { value: 'board', label: '自由画布' },
                        { value: 'brand', label: '品牌规范' },
                        { value: 'workflow', label: '流程' },
                        { value: 'impact', label: '依赖影响' },
                        { value: 'transfer', label: '迁移导出' },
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

                <div className="min-h-0 flex-1 pt-5">
                  <AnimatePresence mode="wait" initial={false}>
                    <motion.div
                      key={tab}
                      variants={viewFadeVariants}
                      initial="initial"
                      animate="animate"
                      exit="exit"
                    >
                      {tab === 'conversations' && (
                        <div className="flex flex-col gap-4">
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
                                className="h-(--control-toolbar) w-full rounded-popover border-border/80 bg-surface px-3 text-xs font-medium"
                              />
                            </div>
                            <button
                              type="button"
                              disabled={!convToMoveIn}
                              onClick={() =>
                                void handleMoveConversation(convToMoveIn, detail.project.id)
                              }
                              className={buttonClass('tonal', 'sm', 'h-(--control-toolbar) rounded-popover')}
                            >
                              移入项目
                            </button>
                          </div>

                          {detail.conversations.length === 0 ? (
                            <p className="py-12 text-center text-sm text-muted-foreground">
                              本项目暂无会话。
                            </p>
                          ) : (
                            <ul className="flex flex-col gap-1">
                              {detail.conversations.map((conv) => (
                                <li
                                  key={conv.id}
                                  className="group relative flex items-center justify-between gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                                >
                                  <button
                                    type="button"
                                    onClick={() => onOpenConversation(conv.id)}
                                    className="flex min-w-0 flex-1 items-center gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                                  >
                                    <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                                      <ChatCircleIcon className={iconSize.sm} aria-hidden="true" />
                                    </span>
                                    <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                                      <span className="flex min-w-0 items-center gap-2">
                                        <span className="truncate text-sm font-medium text-foreground">
                                          {conv.title}
                                        </span>
                                        {conv.archived && (
                                          <Badge variant="warning" className="shrink-0">
                                            已归档
                                          </Badge>
                                        )}
                                      </span>
                                      <span className="text-xs text-muted-foreground tabular-nums">
                                        {formatShortTimestamp(conv.updatedAt)}
                                      </span>
                                    </span>
                                  </button>
                                  <div className="row-hover-actions relative z-10 flex shrink-0 items-center gap-1.5">
                                    <button
                                      type="button"
                                      onClick={() => void handleMoveConversation(conv.id, null)}
                                      className={cn(buttonClass('ghost', 'sm'), 'hover:bg-surface')}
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
                            <p className="py-12 text-center text-sm text-muted-foreground">
                              暂无作品
                            </p>
                          ) : (
                            <ul className="flex flex-col gap-1">
                              {detail.artifacts.map((art) => (
                                <li
                                  key={art.artifactId}
                                  className="group relative flex items-center justify-between gap-3 rounded-card px-3.5 py-3 transition-colors hover:bg-tonal/65 focus-within:bg-tonal/65"
                                >
                                  <button
                                    type="button"
                                    onClick={() =>
                                      onOpenArtifact(
                                        art.conversationId,
                                        art.artifactId,
                                        art.currentVersionId,
                                      )
                                    }
                                    className="flex min-w-0 flex-1 items-center gap-3 text-left outline-none after:absolute after:inset-0 after:rounded-card"
                                  >
                                    <span className="artifact-card-badge flex shrink-0 items-center justify-center rounded-popover bg-tonal text-muted-foreground transition-colors group-hover:bg-surface group-hover:text-foreground">
                                      <ArtifactTypeGlyph type={art.type} className={iconSize.sm} />
                                    </span>
                                    <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                                      <span className="flex min-w-0 items-center gap-2">
                                        <span className="truncate text-sm font-medium text-foreground">
                                          {art.title}
                                        </span>
                                        <Badge variant="neutral" className="shrink-0">
                                          {artifactTypeLabel(art.type)}
                                        </Badge>
                                      </span>
                                      <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                                        <span className="truncate">{art.conversationTitle}</span>
                                        <span aria-hidden="true">·</span>
                                        <span className="shrink-0 tabular-nums">
                                          {formatShortTimestamp(art.updatedAt)}
                                        </span>
                                      </span>
                                    </span>
                                  </button>
                                  <div className="row-hover-actions relative z-10 flex shrink-0 items-center gap-1.5">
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
                                      className={cn(buttonClass('ghost', 'sm'), 'hover:bg-surface')}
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
                                const list = e.currentTarget.files
                                  ? Array.from(e.currentTarget.files)
                                  : []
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
                              setDetachAssetId({
                                id: binding.asset.id,
                                name: binding.displayName,
                              })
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

                            {detail.project.styleOverride?.mode === 'pack' &&
                              (() => {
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

                      {tab === 'board' && (
                        <ProjectBoardView
                          key={detail.project.id}
                          projectId={detail.project.id}
                          onSendSelectionToAi={(payload) => {
                            const projectId = detail.project.id
                            const projectName = detail.project.name
                            void (async () => {
                              try {
                                const result = await createBoardSelectionConversation({
                                  projectId,
                                  projectName,
                                  items: payload.previewItems,
                                })
                                if (!result) {
                                  setStatusNote('交 AI 创建会话失败')
                                  return
                                }
                                const selectedSummary = payload.previewItems
                                  .map((it) => `- [${it.kind}] ${it.label} (${it.id})`)
                                  .join('\n')
                                setStatusNote(
                                  `已将获准框选的 ${payload.previewItems.length} 项画布元素写入项目会话「${result.conversation.title}」草稿：\n${selectedSummary}`,
                                )
                                await refreshAll(projectId)
                                onOpenConversation(result.conversation.id)
                              } catch (e) {
                                setStatusNote(e instanceof Error ? e.message : '交 AI 创建会话失败')
                              }
                            })()
                          }}
                        />
                      )}

                      {tab === 'brand' && (
                        <ProjectBrandPanel
                          key={detail.project.id}
                          projectId={detail.project.id}
                          projectName={detail.project.name}
                        />
                      )}

                      {tab === 'workflow' && (
                        <ProjectWorkflowPanel
                          key={detail.project.id}
                          projectId={detail.project.id}
                          conversationId={detail.conversations[0]?.id ?? null}
                        />
                      )}

                      {tab === 'impact' && (
                        <div className="flex flex-col gap-3">
                          <div className="flex flex-wrap items-center gap-2 text-xs">
                            <select
                              aria-label="选择要分析依赖影响的作品"
                              value={impactArtifactId || detail.artifacts[0]?.artifactId || ''}
                              onChange={(e) =>
                                void loadImpactVersions(e.target.value, detail.project.id)
                              }
                              className="rounded-control border border-border bg-surface px-2.5 py-1.5 text-foreground"
                            >
                              {detail.artifacts.length === 0 ? (
                                <option value="">当前项目暂无作品</option>
                              ) : (
                                detail.artifacts.map((art) => (
                                  <option key={art.artifactId} value={art.artifactId}>
                                    {art.title}
                                  </option>
                                ))
                              )}
                            </select>
                            <select
                              aria-label="选择起始版本"
                              value={impactFromVersion}
                              disabled={impactLoadingVersions || impactVersions.length === 0}
                              onChange={(e) => {
                                setImpactFromVersion(e.target.value)
                                setImpactPreview(null)
                              }}
                              className="rounded-control border border-border bg-surface px-2 py-1.5 text-foreground"
                            >
                              {impactVersions.length === 0 ? (
                                <option value="">{impactLoadingVersions ? '加载版本中…' : '暂无版本'}</option>
                              ) : (
                                impactVersions.map((version) => (
                                  <option key={`from-${version.id}`} value={version.id}>
                                    v{version.versionNumber} ({version.id.slice(0, 8)})
                                  </option>
                                ))
                              )}
                            </select>
                            <span className="text-muted-foreground">→</span>
                            <select
                              aria-label="选择目标版本"
                              value={impactToVersion}
                              disabled={impactLoadingVersions || impactVersions.length === 0}
                              onChange={(e) => {
                                setImpactToVersion(e.target.value)
                                setImpactPreview(null)
                              }}
                              className="rounded-control border border-border bg-surface px-2 py-1.5 text-foreground"
                            >
                              {impactVersions.length === 0 ? (
                                <option value="">{impactLoadingVersions ? '加载版本中…' : '暂无版本'}</option>
                              ) : (
                                impactVersions.map((version) => (
                                  <option key={`to-${version.id}`} value={version.id}>
                                    v{version.versionNumber} ({version.id.slice(0, 8)})
                                  </option>
                                ))
                              )}
                            </select>
                            <button
                              type="button"
                              disabled={
                                detail.artifacts.length === 0 ||
                                impactBusy ||
                                impactLoadingVersions ||
                                !impactFromVersion ||
                                !impactToVersion ||
                                impactFromVersion === impactToVersion
                              }
                              onClick={() => void handleAnalyzeImpact()}
                              className={buttonClass('primary', 'sm')}
                            >
                              {impactBusy ? '分析中…' : '分析依赖影响'}
                            </button>
                          </div>
                          {impactVersions.length < 2 && !impactLoadingVersions && impactArtifactId && (
                            <p className="m-0 text-xs text-muted-foreground">
                              该作品仅有一个版本，无法选择不同的起始/目标版本进行影响分析。
                            </p>
                          )}
                          {impactPreview ? (
                            <DependencyImpactPanel
                              key={`${detail.project.id}:${impactArtifactId}:${impactPreview.fromVersion}:${impactPreview.toVersion}`}
                              artifactId={impactArtifactId || detail.artifacts[0]?.artifactId || ''}
                              preview={impactPreview}
                            />
                          ) : (
                            <p className="m-0 text-xs text-muted-foreground">
                              选择作品与真实版本范围后点击「分析依赖影响」，可预览下游受影响范围并按需勾选更新。
                            </p>
                          )}
                        </div>
                      )}

                      {tab === 'transfer' && (
                        <ProjectTransferPanel projectId={detail.project.id} />
                      )}
                    </motion.div>
                  </AnimatePresence>
                </div>
              </>
            )}
          </>
        )}
      </div>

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
        open={!!editingProject}
        mode="edit"
        initialName={editingProject?.name ?? ''}
        initialDescription={editingProject?.description ?? ''}
        initialInstructions=""
        initialIcon={editingProject?.icon ?? 'folder'}
        onCancel={() => setEditingProject(null)}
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
    </section>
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
