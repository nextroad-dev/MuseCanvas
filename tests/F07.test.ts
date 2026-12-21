/**
 * RF07 · 注册自定义作品类型（行为测试）
 * 覆盖规格 F07：白名单声明式类型可注册、卸载降级只读保留定义、拒绝非白名单可执行脚本键。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF07 · 声明式自定义作品类型注册与只读降级（行为测试）', () => {
  test('白名单声明式作品类型可注册，卸载后降级为 inactive 只读保留而不丢定义', async () => {
    const api = createMockApi()
    const registered = await api.customArtifactTypeRegister({
      typeKey: 'custom.brief_card',
      displayName: '创意简报卡',
      schemaVersion: 1,
      renderer: { layout: 'card', fields: ['goal', 'audience'], titleField: 'goal' },
      exportModes: ['markdown', 'safeStatic'],
      active: true,
    })
    expect(registered.typeKey).toBe('custom.brief_card')
    expect(registered.active).toBe(true)

    const unregistered = await api.customArtifactTypeUnregister('custom.brief_card')
    expect(unregistered).toBe(true)
    const listed = await api.customArtifactTypeList()
    const item = listed.find((t) => t.typeKey === 'custom.brief_card')
    expect(item?.active).toBe(false)
  })

  test('包含 script / 可执行非白名单键的自定义类型注册必须被安全边界拒绝', async () => {
    const api = createMockApi()
    await expect(
      api.customArtifactTypeRegister({
        typeKey: 'custom.evil_eval',
        displayName: '恶意类型',
        schemaVersion: 1,
        renderer: { layout: 'card', script: 'alert(1)' },
        exportModes: ['markdown'],
        active: true,
      }),
    ).rejects.toThrow()
  })
})
