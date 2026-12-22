import { describe, expect, test } from 'bun:test'
import { reorderTabIds, shouldShowNarrowPane } from '@/features/artifact/tab-order'
import { verifyOverlayMessageNonce } from '@/features/artifact/artifact-renderer'
import { isExportPreviewFresh } from '@/features/artifact/export-dialog'
import { createMockApi } from '@/lib/mock-api'

describe('Q02R4 core frontend helpers (real behavior)', () => {
  test('B01 tab reorder and narrow single-pane visibility', () => {
    expect(reorderTabIds(['a', 'b', 'c'], 'c', 'a')).toEqual(['c', 'a', 'b'])
    expect(reorderTabIds(['a', 'b'], 'a', 'a')).toEqual(['a', 'b'])
    expect(reorderTabIds(['a'], 'x', 'a')).toEqual(['a'])
    expect(shouldShowNarrowPane(false, true, true, 'secondary', 'primary')).toBe(true)
    expect(shouldShowNarrowPane(true, true, true, 'secondary', 'primary')).toBe(false)
    expect(shouldShowNarrowPane(true, true, true, 'secondary', 'secondary')).toBe(true)
    expect(shouldShowNarrowPane(true, false, true, 'secondary', 'primary')).toBe(true)
  })

  test('C04 overlay nonce comparison rejects mismatched, empty or different-length values', () => {
    expect(verifyOverlayMessageNonce('nonce-1234567890', 'nonce-1234567890')).toBe(true)
    expect(verifyOverlayMessageNonce('nonce-1234567890', 'nonce-1234567891')).toBe(false)
    expect(verifyOverlayMessageNonce('', '')).toBe(false)
    expect(verifyOverlayMessageNonce('short', 'longer')).toBe(false)
  })

  test('A06 preview freshness requires matching current version', () => {
    const preview = { versionId: 'v1' } as Parameters<typeof isExportPreviewFresh>[0]
    expect(isExportPreviewFresh(preview, 'v1')).toBe(true)
    expect(isExportPreviewFresh(preview, 'v2')).toBe(false)
    expect(isExportPreviewFresh(null, 'v1')).toBe(false)
  })

  test('F07 mock rejects nested executable declarative schema just like Rust', async () => {
    const api = createMockApi()
    const base = { schemaVersion: 1, exportModes: ['raw'], active: true }
    await expect(
      api.customArtifactTypeRegister({
        ...base,
        typeKey: 'bad_onload',
        renderer: { layout: 'card', fields: ['title'], theme: { onload: 'alert(1)' } },
      }),
    ).rejects.toThrow()
    await expect(
      api.customArtifactTypeRegister({
        ...base,
        typeKey: 'bad_iframe',
        renderer: { layout: 'card', sections: [{ title: '<iframe srcdoc=x>', fields: ['a'] }] },
      }),
    ).rejects.toThrow()
    await expect(
      api.customArtifactTypeRegister({
        ...base,
        typeKey: 'bad_style',
        renderer: { layout: 'grid', cardStyle: { background: 'url(javascript:alert(1))' } },
      }),
    ).rejects.toThrow()
    await expect(
      api.customArtifactTypeRegister({
        ...base,
        typeKey: 'safe_card',
        renderer: {
          layout: 'grid',
          fields: ['title', 'notes'],
          titleField: 'title',
          theme: { accent: '#2563eb', font: 'Inter' },
          cardStyle: { radius: '8px', border: true },
          sections: [{ title: 'Details', fields: ['notes'] }],
        },
      }),
    ).resolves.toMatchObject({ typeKey: 'safe_card', active: true })
  })

  test('F08 endpoint validator matches Rust loopback/userinfo contract and ephemeral preview rejects extras', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('Endpoint Project')
    await expect(
      api.syncEnable('http://localhost.evil.com/v1', [proj.id], 'dev-1'),
    ).rejects.toThrow()
    await expect(
      api.syncEnable('http://127.0.0.1@evil.com/v1', [proj.id], 'dev-1'),
    ).rejects.toThrow()
    await expect(
      api.syncEnable('https://user:pass@sync.example.com/v1', [proj.id], 'dev-1'),
    ).rejects.toThrow()
    const loopback = await api.syncEnable('http://[::1]:8787', [proj.id], 'dev-1')
    expect(loopback.enabled).toBe(true)

    const eph = await api.ephemeralSessionCreate(null)
    await expect(
      api.chatPreviewRedactedRequest(eph.id, 'model-1', 'hello', true, [
        { assetId: 'asset-1', slice: { includeAsImage: false } },
      ]),
    ).rejects.toThrow()
  })

  test('F07 mock rejects nested executable declarative custom type schema', async () => {
    const api = createMockApi()
    const def = {
      typeKey: 'story_card',
      schemaVersion: 1,
      renderer: { layout: 'card', fields: ['title'] },
      exportModes: ['raw'],
      active: true,
    }
    await expect(
      api.customArtifactTypeRegister({ ...def, renderer: { layout: 'card', theme: { onload: 'alert(1)' } } }),
    ).rejects.toThrow()
    await expect(
      api.customArtifactTypeRegister({ ...def, renderer: { layout: 'card', sections: [{ title: '<iframe srcdoc=x>' }] } }),
    ).rejects.toThrow()
    const ok = await api.customArtifactTypeRegister({
      ...def,
      renderer: {
        layout: 'grid',
        fields: ['title', 'notes'],
        theme: { accent: '#38bdf8' },
        cardStyle: { radius: '8px' },
        sections: [{ title: 'Details', fields: ['notes'] }],
      },
    })
    expect(ok.typeKey).toBe('story_card')
  })
})
