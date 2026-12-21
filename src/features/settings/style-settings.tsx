import { useEffect, useState } from 'react'
import { motion } from 'motion/react'
import {
  ArrowCounterClockwiseIcon,
  CaretDownIcon,
  CaretRightIcon,
  CheckIcon,
  FloppyDiskIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
  XIcon,
} from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Field } from '@/components/ui/field'
import { AnimatedModalShell } from '@/components/ui/motion-primitives'
import { OverlayPortalProvider } from '@/components/ui/overlay-portal'
import { controlSquare, iconSize } from '@/components/ui/size'
import { cn } from '@/lib/cn'
import { dialogPanelVariants } from '@/lib/motion'
import type {
  CustomStylePack,
  StyleConfig,
  StylePackDeleteImpact,
} from '@/lib/contract'
import {
  createStylePack,
  deleteStylePack,
  getStylePackDeleteImpact,
  updateRuntimePreferences,
  updateStylePack,
  useStore,
} from '@/state/store'
import {
  BUILTIN_STYLE_PRESETS,
  DEFAULT_STYLE_CONFIG,
  DEFAULT_STYLE_PROFILE,
  MAX_PACK_DESCRIPTION_CHARS,
  MAX_PACK_NAME_CHARS,
  MAX_STYLE_PACKS,
  StyleConfigFields,
  describeStyleConfigTags,
  isDefaultStyleConfig,
  matchBuiltinPresetId,
  renderStylePreview,
} from './style-editor'

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err && typeof err.message === 'string') {
    return err.message
  }
  return '操作失败，请重试。'
}

interface PackModalState {
  mode: 'create' | 'edit'
  packId?: string
  initialName: string
  initialDescription: string
  initialConfig: StyleConfig
  applyOnCreate: boolean
}

function StylePackModal({
  modal,
  onClose,
  onSaved,
}: {
  modal: PackModalState | null
  onClose: () => void
  onSaved: (pack: CustomStylePack, applyImmediately: boolean) => void
}) {
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [config, setConfig] = useState<StyleConfig>(DEFAULT_STYLE_CONFIG)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [portalContainer, setPortalContainer] = useState<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!modal) return
    setName(modal.initialName)
    setDescription(modal.initialDescription)
    setConfig(modal.initialConfig)
    setError(null)
    setSaving(false)
  }, [modal])

  useEffect(() => {
    if (!modal) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        if (!saving) onClose()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [modal, saving, onClose])

  const submit = async () => {
    if (!modal || saving) return
    const trimmedName = name.trim()
    if (!trimmedName) {
      setError('请填写风格包名称。')
      return
    }
    if (isDefaultStyleConfig(config)) {
      setError('请至少调整一项风格设置或填写补充说明。')
      return
    }
    setSaving(true)
    setError(null)
    try {
      const payload = {
        name: trimmedName,
        description: description.trim(),
        config,
      }
      const saved =
        modal.mode === 'edit' && modal.packId
          ? await updateStylePack(modal.packId, payload)
          : await createStylePack(payload)
      onSaved(saved, modal.mode === 'create' && modal.applyOnCreate)
      onClose()
    } catch (err) {
      setError(getErrorMessage(err))
    } finally {
      setSaving(false)
    }
  }

  return (
    <AnimatedModalShell
      open={modal !== null}
      onBackdropClick={() => { if (!saving) onClose() }}
      zIndexClass="z-command"
    >
      <motion.section
        role="dialog"
        aria-modal="true"
        aria-label={modal?.mode === 'edit' ? '编辑风格包' : '新建风格包'}
        data-nested-modal="true"
        variants={dialogPanelVariants}
        className="relative flex max-h-[82vh] w-[min(560px,90vw)] flex-col overflow-hidden rounded-panel border border-border bg-canvas shadow-modal"
      >
        <OverlayPortalProvider container={portalContainer}>
          <header className="flex h-(--layout-header) shrink-0 items-center justify-between gap-2 border-b border-border/70 bg-surface/60 px-5">
            <h2 className="truncate text-base font-medium text-foreground">
              {modal?.mode === 'edit' ? '编辑风格包' : '新建风格包'}
            </h2>
            <button
              type="button"
              disabled={saving}
              onClick={onClose}
              aria-label="关闭弹窗"
              className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
            >
              <XIcon weight="bold" className={iconSize.sm} aria-hidden="true" />
            </button>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            <div className="flex flex-col gap-4">
              <div className="grid gap-3 sm:grid-cols-2">
                <Field label="名称" htmlFor="style-pack-name" hint={`${name.trim().length} / ${MAX_PACK_NAME_CHARS}`}>
                  <input
                    id="style-pack-name"
                    type="text"
                    value={name}
                    maxLength={MAX_PACK_NAME_CHARS}
                    disabled={saving}
                    onChange={(e) => {
                      setName(e.target.value)
                      setError(null)
                    }}
                    placeholder="例如：周报汇报、英文写作"
                    className={inputClass}
                  />
                </Field>
                <Field label="简介（可选）" htmlFor="style-pack-desc" hint={`${description.trim().length} / ${MAX_PACK_DESCRIPTION_CHARS}`}>
                  <input
                    id="style-pack-desc"
                    type="text"
                    value={description}
                    maxLength={MAX_PACK_DESCRIPTION_CHARS}
                    disabled={saving}
                    onChange={(e) => setDescription(e.target.value)}
                    placeholder="一句话说明适用场景"
                    className={inputClass}
                  />
                </Field>
              </div>

              <StyleConfigFields
                config={config}
                onChange={(next) => {
                  setConfig(next)
                  setError(null)
                }}
                idPrefix="pack-modal"
                showExtraNote
                disabled={saving}
              />

              {error && (
                <p role="alert" className="text-xs text-danger">
                  {error}
                </p>
              )}
            </div>
          </div>

          <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-border/70 bg-surface/60 px-5 py-3">
            <button
              type="button"
              disabled={saving}
              onClick={onClose}
              className={buttonClass('ghost', 'sm')}
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void submit()}
              className={buttonClass('primary', 'sm')}
            >
              {saving ? '保存中…' : '保存风格包'}
            </button>
          </footer>
          <div ref={setPortalContainer} />
        </OverlayPortalProvider>
      </motion.section>
    </AnimatedModalShell>
  )
}

export function StylePreferencesPage() {
  const profile = useStore((s) => s.preferences.styleProfile)
  const customPacks = useStore((s) => s.stylePacks)
  const [previewOpen, setPreviewOpen] = useState(false)
  const [packModal, setPackModal] = useState<PackModalState | null>(null)
  const [deleteImpact, setDeleteImpact] = useState<StylePackDeleteImpact | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const activeCustomPack =
    profile.activePackId?.startsWith('custom:')
      ? customPacks.find((p) => `custom:${p.id}` === profile.activePackId) ?? null
      : null

  const isAllDefault = isDefaultStyleConfig(profile.config) && profile.activePackId === null
  const previewText = renderStylePreview(profile.config, 'global')

  const applyProfile = async (activePackId: string | null, config: StyleConfig) => {
    setError(null)
    const updated = await updateRuntimePreferences({
      styleProfile: { activePackId, config },
    })
    if (!updated) {
      setError('保存风格设置失败，请重试。')
    }
  }

  const handleConfigChange = (nextConfig: StyleConfig) => {
    const matchedBuiltin = matchBuiltinPresetId(nextConfig)
    const nextPackId =
      matchedBuiltin && matchedBuiltin !== 'builtin:balanced' ? matchedBuiltin : null
    void applyProfile(nextPackId, nextConfig)
  }

  const handleSelectBuiltin = (presetId: string, config: StyleConfig) => {
    void applyProfile(presetId === 'builtin:balanced' ? null : presetId, config)
  }

  const handleSelectCustomPack = (pack: CustomStylePack) => {
    void applyProfile(`custom:${pack.id}`, pack.config)
  }

  const handleReset = () => {
    void applyProfile(DEFAULT_STYLE_PROFILE.activePackId, DEFAULT_STYLE_CONFIG)
  }

  const handleRequestDelete = async (pack: CustomStylePack) => {
    setError(null)
    try {
      const impact = await getStylePackDeleteImpact(pack.id)
      setDeleteImpact(impact)
    } catch (err) {
      setError(getErrorMessage(err))
    }
  }

  const handleConfirmDelete = async () => {
    if (!deleteImpact || deleting) return
    setDeleting(true)
    setError(null)
    try {
      await deleteStylePack(deleteImpact.packId)
      setDeleteImpact(null)
    } catch (err) {
      setError(getErrorMessage(err))
    } finally {
      setDeleting(false)
    }
  }

  const deleteDescription = (() => {
    if (!deleteImpact) return ''
    const notes: string[] = ['删除后无法恢复。']
    if (deleteImpact.usedByGlobal) {
      notes.push('当前全局风格将保留现有参数并转为自由组合。')
    }
    if (deleteImpact.projectNames.length > 0) {
      notes.push(
        `已绑定此风格包的项目（${deleteImpact.projectNames.join('、')}）将保留当前风格参数并转为「项目自定义」。`,
      )
    }
    return notes.join(' ')
  })()

  return (
    <div className="flex flex-col gap-5">
      {/* Section 1: Built-in presets & user custom style packs */}
      <section aria-label="风格包" className="flex flex-col gap-3">
        <div className="flex items-center justify-between gap-2">
          <div className="text-xs font-medium text-muted-foreground">内置预设</div>
          <button
            type="button"
            disabled={customPacks.length >= MAX_STYLE_PACKS}
            onClick={() =>
              setPackModal({
                mode: 'create',
                initialName: '',
                initialDescription: '',
                initialConfig: { ...profile.config },
                applyOnCreate: false,
              })
            }
            className={buttonClass('ghost', 'sm')}
          >
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
            <span>新建风格包</span>
          </button>
        </div>

        <div className="flex flex-wrap gap-1.5" role="group" aria-label="内置风格预设">
          {BUILTIN_STYLE_PRESETS.map((preset) => {
            const active =
              profile.activePackId === preset.id ||
              (preset.id === 'builtin:balanced' && isAllDefault)
            return (
              <button
                key={preset.id}
                type="button"
                aria-pressed={active}
                title={preset.description}
                onClick={() => handleSelectBuiltin(preset.id, preset.config)}
                className={cn(
                  'inline-flex h-(--control-xs) items-center gap-1.5 rounded-control border px-3 text-xs font-medium transition-colors motion-press',
                  active
                    ? 'border-border-focus bg-selected-surface text-foreground shadow-soft'
                    : 'border-border bg-surface text-muted-foreground hover:border-border-control hover:text-foreground',
                )}
              >
                {active && <CheckIcon weight="bold" className={iconSize.xs} aria-hidden="true" />}
                <span>{preset.name}</span>
              </button>
            )
          })}
        </div>

        {customPacks.length > 0 && (
          <div className="flex flex-col gap-1.5">
            <div className="text-xs font-medium text-muted-foreground">
              我的风格包（{customPacks.length}/{MAX_STYLE_PACKS}）
            </div>
            <div className="settings-card">
              {customPacks.map((pack) => {
                const active = profile.activePackId === `custom:${pack.id}`
                const subtitle =
                  pack.description.trim() ||
                  describeStyleConfigTags(pack.config).join(' · ') ||
                  '自定义风格'
                return (
                  <div
                    key={pack.id}
                    className="flex min-h-(--control-lg) items-center justify-between gap-2 border-b border-border/60 py-2 last:border-b-0"
                  >
                    <button
                      type="button"
                      onClick={() => handleSelectCustomPack(pack)}
                      className="flex min-w-0 flex-1 items-center gap-2 rounded-control px-1.5 py-1 text-left transition-colors hover:bg-tonal/60"
                    >
                      <span className="flex min-w-0 flex-1 flex-col">
                        <span className="flex items-center gap-2">
                          <span className="truncate text-sm font-medium text-foreground">
                            {pack.name}
                          </span>
                          {active && (
                            <span className="inline-flex shrink-0 items-center rounded-control bg-selected-surface px-1.5 py-0.5 text-xs font-medium text-foreground">
                              当前使用
                            </span>
                          )}
                        </span>
                        <span className="mt-0.5 truncate text-xs text-muted-foreground">
                          {subtitle}
                        </span>
                      </span>
                    </button>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        aria-label={`编辑风格包 ${pack.name}`}
                        title="编辑风格包"
                        onClick={() =>
                          setPackModal({
                            mode: 'edit',
                            packId: pack.id,
                            initialName: pack.name,
                            initialDescription: pack.description,
                            initialConfig: pack.config,
                            applyOnCreate: false,
                          })
                        }
                        className={cn(buttonClass('ghost', 'sm'), controlSquare.sm, 'px-0')}
                      >
                        <PencilSimpleIcon className={iconSize.xs} aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        aria-label={`删除风格包 ${pack.name}`}
                        title="删除风格包"
                        onClick={() => void handleRequestDelete(pack)}
                        className={cn(
                          buttonClass('ghost', 'sm'),
                          controlSquare.sm,
                          'px-0 hover:text-danger',
                        )}
                      >
                        <TrashIcon className={iconSize.xs} aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                )
              })}
            </div>
          </div>
        )}
      </section>

      {/* Section 2: Active global dimensions */}
      <StyleConfigFields
        config={profile.config}
        onChange={handleConfigChange}
        idPrefix="global-style"
        showExtraNote={false}
      />

      {/* Show active extraNote transparently when present from an applied pack */}
      {profile.config.extraNote.trim().length > 0 && (
        <div className="flex items-start justify-between gap-3 rounded-control border border-border bg-tonal/50 px-3 py-2.5 text-xs">
          <div className="min-w-0 flex-1">
            <div className="font-medium text-foreground">
              {activeCustomPack ? `来自「${activeCustomPack.name}」的补充说明` : '当前附带的风格补充说明'}
            </div>
            <p className="mt-0.5 whitespace-pre-wrap text-muted-foreground">
              {profile.config.extraNote}
            </p>
          </div>
          {activeCustomPack ? (
            <button
              type="button"
              onClick={() =>
                setPackModal({
                  mode: 'edit',
                  packId: activeCustomPack.id,
                  initialName: activeCustomPack.name,
                  initialDescription: activeCustomPack.description,
                  initialConfig: activeCustomPack.config,
                  applyOnCreate: false,
                })
              }
              className={buttonClass('ghost', 'sm')}
            >
              编辑
            </button>
          ) : (
            <button
              type="button"
              onClick={() => handleConfigChange({ ...profile.config, extraNote: '' })}
              className={buttonClass('ghost', 'sm')}
            >
              清除
            </button>
          )}
        </div>
      )}

      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}

      {/* Section 3: Collapsible prompt preview & actions */}
      <div className="flex flex-col gap-3 border-t border-border pt-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            type="button"
            aria-expanded={previewOpen}
            onClick={() => setPreviewOpen((prev) => !prev)}
            className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
          >
            {previewOpen ? (
              <CaretDownIcon className={iconSize.xs} aria-hidden="true" />
            ) : (
              <CaretRightIcon className={iconSize.xs} aria-hidden="true" />
            )}
            <span>查看生效提示词预览</span>
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={isDefaultStyleConfig(profile.config) || customPacks.length >= MAX_STYLE_PACKS}
              onClick={() =>
                setPackModal({
                  mode: 'create',
                  initialName: '',
                  initialDescription: '',
                  initialConfig: { ...profile.config },
                  applyOnCreate: true,
                })
              }
              className={buttonClass('tonal', 'sm')}
            >
              <FloppyDiskIcon className={iconSize.xs} aria-hidden="true" />
              <span>存为风格包</span>
            </button>
            <button
              type="button"
              disabled={isAllDefault}
              onClick={handleReset}
              className={buttonClass('ghost', 'sm')}
            >
              <ArrowCounterClockwiseIcon className={iconSize.xs} aria-hidden="true" />
              <span>恢复默认</span>
            </button>
          </div>
        </div>

        {previewOpen && (
          <pre className="overflow-x-auto whitespace-pre-wrap rounded-control border border-border bg-tonal/50 p-3 font-sans text-xs leading-relaxed text-muted-foreground select-text">
            {previewText ?? '当前为默认风格，不会向模型注入额外风格指令。'}
          </pre>
        )}
      </div>

      <StylePackModal
        modal={packModal}
        onClose={() => setPackModal(null)}
        onSaved={(saved, applyImmediately) => {
          if (applyImmediately) {
            void applyProfile(`custom:${saved.id}`, saved.config)
          }
        }}
      />

      <ConfirmDialog
        open={deleteImpact !== null}
        title={deleteImpact ? `删除风格包「${deleteImpact.name}」？` : '删除风格包？'}
        description={deleteDescription}
        cancelLabel="取消"
        confirmLabel={deleting ? '删除中…' : '删除'}
        confirmVariant="danger"
        confirmDisabled={deleting}
        onCancel={() => { if (!deleting) setDeleteImpact(null) }}
        onConfirm={() => void handleConfirmDelete()}
      />
    </div>
  )
}
