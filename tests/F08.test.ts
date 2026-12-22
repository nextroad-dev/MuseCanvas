/**
 * RF08 · 自选跨设备同步（真实前端行为测试）
 * 覆盖规格 F08：默认关闭零上传、逐项目显式勾选与排除敏感类别说明、真实同步 API 参数不伪造回执。
 */
import { afterEach, describe, expect, test } from 'bun:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { CrossDeviceSyncPanel } from '@/features/settings/sync'
import * as realApi from '@/lib/api'

const originalWindow = (globalThis as { window?: unknown }).window

function buttonAttrs(html: string, label: string): string {
  const escaped = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const match = html.match(
    new RegExp(`<button([^>]*)>(?:(?!</button>)[\\s\\S])*?${escaped}</button>`),
  )
  return match?.[1] ?? ''
}

describe('RF08 · 自选端到端加密跨设备同步与冲突保护（真实前端行为）', () => {
  afterEach(() => {
    ;(globalThis as { window?: unknown }).window = originalWindow
  })

  test('同步面板默认关闭且不预选任何项目，预览与启用均禁用并明确排除敏感类别', () => {
    const html = renderToStaticMarkup(createElement(CrossDeviceSyncPanel))
    expect(html).toContain('aria-label="自选跨设备加密同步"')
    expect(html).toContain('端到端加密跨设备同步（默认关闭）')
    expect(html).toContain('仅同步获选项目内显式勾选的作品版本、依赖资源与画布')
    expect(html).toContain(
      '默认排除聊天、原文来源、私有品牌资源、记忆、日志与凭据；严格离线优先级高于同步。',
    )
    expect(html).toContain('选择要同步的项目（默认不选，已选 0 个）')
    expect(html).toContain('当前工作区暂无可同步项目，请先在「项目」中创建项目。')
    expect(html).toContain('自定义 HTTPS 同步端点 (https://...)')
    expect(html).toContain('已配对设备标识')
    expect(html).toContain('配对密钥（新设备共享，≥12 字符；已有设备留空保留原密钥）')
    expect(html).toContain('type="url"')
    expect(html).toContain('type="password"')
    expect(buttonAttrs(html, '预览同步清单')).toContain('disabled=""')
    expect(buttonAttrs(html, '启用加密同步')).toContain('disabled=""')
    expect(html).not.toContain('停用并撤销令牌')
    expect(html).not.toContain('立即同步一次')
    expect(html).not.toContain('更新同步配置')
    expect(html).not.toContain('待同步作品版本')
    expect(html).not.toContain('严格离线模式已开启：同步已自动暂停')
    expect(html).toContain('aria-label="远端删除所属项目"')
    expect(html).toContain('确认远端删除')
    expect(html).not.toContain('选择要同步的项目（默认不选，已选 1 个）')
  })

  test('真实同步 API 包装传递端点/项目范围，远端删除永不信任客户端回执且撤销调用独立命令', async () => {
    const calls: Array<{ cmd: string; args: unknown }> = []
    const previousWindow = (globalThis as { window?: unknown }).window
    ;(globalThis as { window?: unknown }).window = {
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string, args: unknown) => {
          calls.push({ cmd, args })
          if (cmd === 'sync_config_get') {
            return {
              enabled: false,
              endpoint: null,
              projectIds: [],
              pairedDeviceId: null,
              projectScopes: [],
            }
          }
          if (cmd === 'sync_preview_scope') {
            return {
              projectId: 'proj-f08',
              includedVersions: ['ver-1'],
              includedAssets: [],
              includedBoard: true,
              excludedCategories: ['credentials', 'chatHistory'],
              missingDependencies: [],
            }
          }
          if (cmd === 'sync_confirm_remote_delete') {
            return {
              id: 'tomb-1',
              projectId: 'proj-f08',
              objectId: 'obj-1',
              deletedAt: 1,
              remoteConfirmed: true,
              receiptId: 'server-delete-1',
            }
          }
          if (cmd === 'sync_disable_and_revoke') {
            return {
              enabled: false,
              endpoint: null,
              projectIds: [],
              pairedDeviceId: null,
              projectScopes: [],
            }
          }
          return {
            enabled: true,
            endpoint: 'https://sync.example.com/v1',
            projectIds: ['proj-f08'],
            pairedDeviceId: 'device-alpha',
            projectScopes: [
              {
                projectId: 'proj-f08',
                selectedVersionIds: ['ver-1'],
                includeAssets: false,
                includeBoard: true,
              },
            ],
          }
        },
      },
    }
    try {
      const config = await realApi.syncConfigGet()
      expect(config.enabled).toBe(false)
      expect(config.projectIds).toEqual([])

      const preview = await realApi.syncPreviewScope('proj-f08', ['ver-1'], true, false)
      expect(preview.excludedCategories).toContain('credentials')
      expect(preview.excludedCategories).toContain('chatHistory')
      expect(preview.includedBoard).toBe(true)

      const enabled = await realApi.syncEnable(
        'https://sync.example.com/v1',
        ['proj-f08'],
        'device-alpha',
        null,
        false,
        false,
        null,
        [
          {
            projectId: 'proj-f08',
            selectedVersionIds: ['ver-1'],
            includeAssets: false,
            includeBoard: true,
          },
        ],
      )
      expect(enabled.enabled).toBe(true)
      expect(enabled.projectScopes).toEqual([
        {
          projectId: 'proj-f08',
          selectedVersionIds: ['ver-1'],
          includeAssets: false,
          includeBoard: true,
        },
      ])

      const tombstone = await realApi.syncConfirmRemoteDelete('proj-f08', 'obj-1', true)
      expect(tombstone.remoteConfirmed).toBe(true)
      expect(tombstone.receiptId).toBe('server-delete-1')

      const revoked = await realApi.syncDisableAndRevoke()
      expect(revoked.enabled).toBe(false)
      expect(revoked.projectIds).toEqual([])
      expect(revoked.projectScopes).toEqual([])

      expect(calls.map((entry) => entry.cmd)).toEqual([
        'sync_config_get',
        'sync_preview_scope',
        'sync_enable',
        'sync_confirm_remote_delete',
        'sync_disable_and_revoke',
      ])
      expect(calls[1]?.args).toEqual({
        projectId: 'proj-f08',
        selectedVersionIds: ['ver-1'],
        includeBoard: true,
        includeAssets: false,
      })
      expect(calls[2]?.args).toMatchObject({
        endpoint: 'https://sync.example.com/v1',
        projectIds: ['proj-f08'],
        pairedDeviceId: 'device-alpha',
        projectScopes: [
          {
            projectId: 'proj-f08',
            selectedVersionIds: ['ver-1'],
            includeAssets: false,
            includeBoard: true,
          },
        ],
      })
      expect(calls[3]?.args).toEqual({
        projectId: 'proj-f08',
        objectId: 'obj-1',
        confirmed: true,
        remoteReceiptId: null,
      })
      expect(calls[4]?.args).toEqual({})
    } finally {
      ;(globalThis as { window?: unknown }).window = previousWindow
    }
  })
})
