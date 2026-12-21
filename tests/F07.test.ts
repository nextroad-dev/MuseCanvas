/**
 * RF07 · 注册自定义作品类型（行为测试）
 * 覆盖规格 F07：白名单声明式类型可注册、卸载降级只读保留定义、拒绝非白名单可执行脚本键。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RF07 · 声明式自定义作品类型注册与只读降级（行为测试）', () => {
  test('合法声明式卡片可注册并卸载降级为 inactive，非法可执行键被拒绝', async () => {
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

    // 包含可执行脚本/非白名单键必须被拒绝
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

    // 卸载后转为 inactive（只读降级，不丢历史）
    const unregistered = await api.customArtifactTypeUnregister('custom.brief_card')
    expect(unregistered).toBe(true)
    const listed = await api.customArtifactTypeList()
    const item = listed.find((t) => t.typeKey === 'custom.brief_card')
    expect(item?.active).toBe(false)
  })
})
