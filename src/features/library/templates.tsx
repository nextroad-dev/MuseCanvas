import { useCallback, useEffect, useState } from 'react'
import { DownloadSimpleIcon, PlusIcon, SparkleIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { LocalTemplate, TemplateParamDef } from '@/lib/contract'

const TEMPLATE_TYPES = ['markdown', 'html', 'slides', 'chart', 'sheet', 'composition'] as const

export function TemplatesView() {
  const [templates, setTemplates] = useState<LocalTemplate[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [renderedPreview, setRenderedPreview] = useState<string | null>(null)
  const [importOpen, setImportOpen] = useState(false)
  const [importPayload, setImportPayload] = useState('')
  const [editorName, setEditorName] = useState('')
  const [editorType, setEditorType] = useState<string>('markdown')
  const [editorContent, setEditorContent] = useState('')
  const [editorParamsText, setEditorParamsText] = useState('[]')
  const [editorDefaultsText, setEditorDefaultsText] = useState('{}')
  const [saving, setSaving] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  const refresh = useCallback(async () => {
    try {
      const list = await api.templateList()
      setTemplates(list)
      setSelectedId((current) => {
        if (current && list.some((t) => t.id === current)) return current
        return list[0]?.id ?? null
      })
    } catch (e) {
      setError(e instanceof Error ? e.message : '加载本地模板失败')
    }
  }, [])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const selected = templates.find((t) => t.id === selectedId) ?? null

  useEffect(() => {
    if (!selected) {
      setEditorName('')
      setEditorType('markdown')
      setEditorContent('')
      setEditorParamsText('[]')
      setEditorDefaultsText('{}')
      return
    }
    setEditorName(selected.name)
    setEditorType(selected.artifactType)
    setEditorContent(selected.content)
    setEditorParamsText(JSON.stringify(selected.params, null, 2))
    setEditorDefaultsText(JSON.stringify(selected.defaults, null, 2))
    setParamValues({})
    setRenderedPreview(null)
  }, [selected?.id])

  const handleSelectTemplate = (tpl: LocalTemplate) => {
    setSelectedId(tpl.id)
    setError(null)
    setNotice(null)
  }

  const handleRender = async () => {
    if (!selected) return
    setError(null)
    try {
      const res = await api.templateRender(selected.id, paramValues)
      setRenderedPreview(res.content)
    } catch (e) {
      setError(e instanceof Error ? e.message : '参数替换失败')
    }
  }

  const handleExport = async () => {
    if (!selected) return
    setError(null)
    try {
      const json = await api.templateExport(selected.id)
      setRenderedPreview(json)
    } catch (e) {
      setError(e instanceof Error ? e.message : '导出模板失败')
    }
  }

  const handleImport = async () => {
    if (!importPayload.trim()) return
    setError(null)
    try {
      const imported = await api.templateImport(importPayload.trim())
      setImportPayload('')
      setImportOpen(false)
      await refresh()
      setSelectedId(imported.id)
      setNotice(`已导入模板「${imported.name}」`)
    } catch (e) {
      setError(e instanceof Error ? e.message : '导入模板 JSON 失败')
    }
  }

  const handleSaveEditor = async () => {
    if (!selected) return
    setSaving(true)
    setError(null)
    setNotice(null)
    try {
      let params: TemplateParamDef[]
      let defaults: Record<string, string>
      try {
        const parsedParams = JSON.parse(editorParamsText) as unknown
        if (!Array.isArray(parsedParams)) throw new Error('参数定义必须是 JSON 数组')
        params = parsedParams as TemplateParamDef[]
        const parsedDefaults = JSON.parse(editorDefaultsText) as unknown
        if (!parsedDefaults || typeof parsedDefaults !== 'object' || Array.isArray(parsedDefaults)) {
          throw new Error('默认值必须是 JSON 对象')
        }
        defaults = parsedDefaults as Record<string, string>
      } catch (parseError) {
        throw new Error(
          parseError instanceof Error ? `编辑器 JSON 无效：${parseError.message}` : '编辑器 JSON 无效',
        )
      }
      const saved = await api.templateSave({
        id: selected.id,
        name: editorName,
        artifactType: editorType,
        content: editorContent,
        params,
        defaults,
        assetHashes: selected.assetHashes,
      })
      await refresh()
      setSelectedId(saved.id)
      setNotice(`已保存模板「${saved.name}」`)
    } catch (e) {
      setError(e instanceof Error ? e.message : '保存模板失败')
    } finally {
      setSaving(false)
    }
  }

  const handleCreateQuick = async () => {
    setError(null)
    try {
      const created = await api.templateSave({
        name: `新模板 ${templates.length + 1}`,
        artifactType: 'markdown',
        content: '# {{title}}\n\n主色：{{accent}}',
        params: [
          { key: 'title', label: '标题', kind: 'text', required: true, defaultValue: null },
          { key: 'accent', label: '颜色', kind: 'text', required: false, defaultValue: 'brand-accent' },
        ],
        defaults: { accent: 'brand-accent' },
        assetHashes: [],
      })
      await refresh()
      setSelectedId(created.id)
    } catch (e) {
      setError(e instanceof Error ? e.message : '创建模板失败')
    }
  }

  return (
    <div className="flex flex-col gap-4 p-4">
      <div className="flex items-center justify-between gap-2">
        <div>
          <h2 className="text-title text-foreground">本地模板</h2>
          <p className="text-xs text-muted-foreground">受限安全占位符替换（禁止表达式执行），支持导入导出与撞名另存。</p>
        </div>
        <div className="flex items-center gap-2">
          <button type="button" onClick={() => setImportOpen((v) => !v)} className={buttonClass('tonal', 'sm')}>
            <span>导入 JSON</span>
          </button>
          <button type="button" onClick={() => void handleCreateQuick()} className={buttonClass('primary', 'sm')}>
            <PlusIcon className={iconSize.xs} aria-hidden="true" />
            <span>新建模板</span>
          </button>
        </div>
      </div>

      {templates.length > 0 && (
        <div role="listbox" aria-label="模板列表" className="flex flex-wrap items-center gap-1.5">
          {templates.map((tpl) => (
            <button
              key={tpl.id}
              type="button"
              role="option"
              aria-selected={tpl.id === selectedId}
              onClick={() => handleSelectTemplate(tpl)}
              className={buttonClass(tpl.id === selectedId ? 'primary' : 'ghost', 'sm')}
            >
              {tpl.name}
            </button>
          ))}
        </div>
      )}

      {importOpen && (
        <div className="flex flex-col gap-2 rounded-card border border-border bg-surface p-3">
          <textarea
            value={importPayload}
            onChange={(e) => setImportPayload(e.target.value)}
            rows={4}
            placeholder="粘贴导出的模板 JSON，撞名时将自动另存"
            className={inputClass}
          />
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => setImportOpen(false)} className={buttonClass('ghost', 'sm')}>
              取消
            </button>
            <button type="button" onClick={() => void handleImport()} className={buttonClass('primary', 'sm')}>
              确认导入
            </button>
          </div>
        </div>
      )}

      {error && (
        <div role="alert" className="flex items-center gap-1.5 rounded-control bg-danger-soft px-3 py-2 text-xs text-danger">
          <WarningCircleIcon className={iconSize.xs} aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {notice && (
        <div role="status" className="rounded-control bg-success-soft px-3 py-2 text-xs text-success">
          {notice}
        </div>
      )}

      {selected && (
        <div className="flex flex-col gap-3 rounded-card border border-border bg-surface p-4">
          <div className="flex items-center justify-between gap-2">
            <span className="text-module text-foreground">{selected.name}</span>
            <div className="flex items-center gap-2">
              <button type="button" onClick={() => void handleRender()} className={buttonClass('tonal', 'sm')}>
                <SparkleIcon className={iconSize.xs} aria-hidden="true" />
                <span>渲染预览</span>
              </button>
              <button type="button" onClick={() => void handleExport()} className={buttonClass('ghost', 'sm')}>
                <DownloadSimpleIcon className={iconSize.xs} aria-hidden="true" />
                <span>导出 JSON</span>
              </button>
            </div>
          </div>

          <div className="flex flex-col gap-2 rounded-control border border-border bg-tonal/30 p-2.5">
            <span className="text-xs font-medium text-foreground">模板编辑（参数定义与默认值使用 JSON）</span>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>模板名称</span>
                <input
                  type="text"
                  aria-label="模板名称"
                  value={editorName}
                  onChange={(e) => setEditorName(e.target.value)}
                  className={inputClass}
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>目标作品类型</span>
                <select
                  aria-label="模板目标作品类型"
                  value={editorType}
                  onChange={(e) => setEditorType(e.target.value)}
                  className={inputClass}
                >
                  {TEMPLATE_TYPES.map((t) => (
                    <option key={t} value={t}>
                      {t}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            <label className="flex flex-col gap-1 text-xs text-muted-foreground">
              <span>模板内容（占位符 {"{{key}}"}）</span>
              <textarea
                aria-label="模板内容"
                rows={4}
                value={editorContent}
                onChange={(e) => setEditorContent(e.target.value)}
                className={inputClass}
              />
            </label>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>参数定义 JSON</span>
                <textarea
                  aria-label="模板参数定义 JSON"
                  rows={4}
                  value={editorParamsText}
                  onChange={(e) => setEditorParamsText(e.target.value)}
                  className={inputClass}
                />
              </label>
              <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>默认值 JSON</span>
                <textarea
                  aria-label="模板默认值 JSON"
                  rows={4}
                  value={editorDefaultsText}
                  onChange={(e) => setEditorDefaultsText(e.target.value)}
                  className={inputClass}
                />
              </label>
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                disabled={saving || !editorName.trim() || !editorContent.trim()}
                onClick={() => void handleSaveEditor()}
                className={buttonClass('primary', 'sm')}
              >
                {saving ? '保存中…' : '保存模板编辑'}
              </button>
            </div>
          </div>

          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            {selected.params.map((p) => (
              <label key={p.key} className="flex flex-col gap-1 text-xs text-muted-foreground">
                <span>
                  {p.label} {p.required ? '*' : ''}
                </span>
                <input
                  type="text"
                  value={paramValues[p.key] ?? p.defaultValue ?? ''}
                  onChange={(e) => setParamValues((prev) => ({ ...prev, [p.key]: e.target.value }))}
                  className={inputClass}
                />
              </label>
            ))}
          </div>

          {renderedPreview !== null && (
            <pre className="m-0 overflow-auto rounded-control border border-border bg-canvas p-3 font-mono text-xs text-foreground">
              {renderedPreview}
            </pre>
          )}
        </div>
      )}
    </div>
  )
}
