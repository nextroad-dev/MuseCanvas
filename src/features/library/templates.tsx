import { useCallback, useEffect, useState } from 'react'
import { DownloadSimpleIcon, PlusIcon, SparkleIcon, WarningCircleIcon } from '@/components/icons/muse'
import { buttonClass, inputClass } from '@/components/ui/button'
import { iconSize } from '@/components/ui/size'
import { api } from '@/lib/backend'
import type { LocalTemplate } from '@/lib/contract'

export function TemplatesView() {
  const [templates, setTemplates] = useState<LocalTemplate[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [renderedPreview, setRenderedPreview] = useState<string | null>(null)
  const [importOpen, setImportOpen] = useState(false)
  const [importPayload, setImportPayload] = useState('')
  const [error, setError] = useState<string | null>(null)

  const refresh = useCallback(async () => {
    try {
      const list = await api.templateList()
      setTemplates(list)
      if (!selectedId && list[0]) setSelectedId(list[0].id)
    } catch (e) {
      setError(e instanceof Error ? e.message : '加载本地模板失败')
    }
  }, [selectedId])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const selected = templates.find((t) => t.id === selectedId) ?? null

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
    } catch (e) {
      setError(e instanceof Error ? e.message : '导入模板 JSON 失败')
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
