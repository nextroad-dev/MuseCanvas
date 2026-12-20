import { describe, expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  formatAttachmentCitationBadge,
  validateAttachmentBatch,
} from '../src/features/attachments/attachment-helpers'
import {
  canSelectProjectAssetInContext,
  ProjectAssetList,
} from '../src/features/attachments/project-asset-list'
import type { AttachmentCitationRef } from '../src/features/attachments/types'

function baseCitation(overrides: Partial<AttachmentCitationRef>): AttachmentCitationRef {
  return {
    sourceId: 's1',
    assetId: 'a1',
    sha256: '1234567890abcdef'.repeat(4),
    originalName: '附件',
    sourceKind: 'attachmentPage',
    snippetBasis: 'attachmentExcerpt',
    locator: {},
    snippet: '',
    localLabel: 'F1',
    warnings: [],
    ...overrides,
  }
}

describe('WS4 引用徽章按真实文件类型生成切片摘要', () => {
  test('PDF 页码定位显示页码，而不是 CSV/PDF 硬编码混用', () => {
    const badge = formatAttachmentCitationBadge(
      baseCitation({
        originalName: '合同.pdf',
        sourceKind: 'attachmentPage',
        locator: { pageStart: 3, pageEnd: 3 },
      }),
    )
    expect(badge).toContain('第 3 页')
  })

  test('XLSX 工作表定位显示工作表与行列范围', () => {
    const badge = formatAttachmentCitationBadge(
      baseCitation({
        originalName: '台账.xlsx',
        sourceKind: 'tableRow',
        locator: { sheetName: 'Sheet1', rowStart: 2, rowEnd: 6, colStart: 1, colEnd: 4 },
      }),
    )
    expect(badge).toContain('工作表「Sheet1」')
    expect(badge).toContain('行 2-6')
  })

  test('DOCX 段落定位显示段落范围', () => {
    const badge = formatAttachmentCitationBadge(
      baseCitation({
        originalName: '大纲.docx',
        sourceKind: 'attachmentPage',
        locator: { lineStart: 4, lineEnd: 7 },
      }),
    )
    expect(badge).toContain('第 4-7 段')
  })

  test('图片定位显示完整图像', () => {
    const badge = formatAttachmentCitationBadge(
      baseCitation({
        originalName: '截图.png',
        locator: { includeAsImage: true },
      }),
    )
    expect(badge).toContain('完整图像')
  })
})

describe('WS4 项目资料导入前沿用与聊天一致的批次校验', () => {
  test('拒绝空文件、宏文件与超单文件上限，放行受支持类型', () => {
    const res = validateAttachmentBatch([
      { name: 'notes.txt', size: 512 },
      { name: 'macro.docm', size: 1024 },
      { name: 'empty.csv', size: 0 },
      { name: 'huge.pdf', size: 26 * 1024 * 1024 },
    ])
    expect(res.batchError).toBeNull()
    expect(res.accepted).toHaveLength(1)
    expect(res.rejected).toHaveLength(3)
    expect(res.rejected.some((r) => r.name === 'macro.docm')).toBe(true)
  })
})

describe('WS4 项目资料列表统一到共享组件', () => {
  const source = readFileSync(
    join(process.cwd(), 'src', 'features', 'projects', 'projects-view.tsx'),
    'utf8',
  )
  const componentSource = readFileSync(
    join(process.cwd(), 'src', 'features', 'attachments', 'project-asset-list.tsx'),
    'utf8',
  )

  test('projects-view 复用 ProjectAssetList 且不再内联重复列表', () => {
    expect(source).toContain('ProjectAssetList')
    expect(source).toContain("from '@/features/attachments'")
    // 旧内联资料列表的行结构必须全部移除，不留第二份实现。
    expect(source).not.toContain('detail.assets.map')
    expect(source).not.toContain('project-asset-ctx-')
    expect(source).not.toContain('PaperclipIcon')
  })

  test('编排顺序：批次校验 → 导入 → 逐条绑定 → 刷新详情', () => {
    const start = source.indexOf('const handleImportAssets')
    expect(start).toBeGreaterThan(-1)
    const end = source.indexOf('const handleCopyArtifact', start)
    const body = source.slice(start, end)
    const iValidate = body.indexOf('validateAttachmentBatch')
    const iImport = body.indexOf('attachmentImportBytes')
    const iBind = body.indexOf('client.attachAsset')
    const iRefresh = body.indexOf('refreshAll(detail.project.id)')
    expect(iValidate).toBeGreaterThan(-1)
    expect(iImport).toBeGreaterThan(iValidate)
    expect(iBind).toBeGreaterThan(iImport)
    expect(iRefresh).toBeGreaterThan(iBind)
  })

  test('导入期间按钮禁用并显示导入中文案', () => {
    expect(source).toContain('disabled={importingAsset}')
    expect(source).toContain('导入中…')
  })

  test('绑定部分失败时继续其余资产并汇总提示', () => {
    expect(source).toContain('bindFailures')
    expect(source).toContain('部分资料绑定失败')
  })

  test('不再保留外部导入回调死路径', () => {
    expect(source).not.toContain('onRequestImportAsset')
  })

  test('移出确认只保留一条路径：页面 ConfirmDialog，组件内无重复确认面板', () => {
    expect(source).toContain('open={!!detachAssetId}')
    expect(componentSource).not.toContain('setConfirmingAssetId')
    expect(componentSource).not.toContain('onCheckImpact')
    expect(componentSource).not.toContain('确认移出')
  })

  test('组件：预览回调可选，未传入时不渲染预览按钮', () => {
    expect(componentSource).toContain('onPreview &&')
  })

  test('组件：待确认徽标与开关禁用对齐 confirmed 真实字段', () => {
    expect(componentSource).toContain('!asset.confirmed')
    expect(componentSource).toContain('待确认')
    expect(componentSource).toContain('disabled={!selectable}')
  })
})

describe('WS4 项目资料上下文可选判定纯函数', () => {
  test('仅 confirmed 资产可开启用于对话', () => {
    expect(canSelectProjectAssetInContext({ confirmed: true })).toBe(true)
    expect(canSelectProjectAssetInContext({ confirmed: false })).toBe(false)
  })

  test('共享组件已导出供项目页复用', () => {
    expect(typeof ProjectAssetList).toBe('function')
  })
})
