/**
 * RB07 · 临时会话并检查脱敏请求（行为测试）
 * 覆盖规格 B07：脱敏预览遮蔽 Bearer JWT、sk- 密钥、ghp_ 令牌、邮箱与私钥块；临时会话创建、关闭后零落盘残留。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB07 · 临时会话（零落盘）与脱敏请求预览（行为测试）', () => {
  test('脱敏请求预览彻底遮蔽 Bearer JWT、API Key、GitHub Token、邮箱与 PEM 私钥', async () => {
    const api = createMockApi()
    const eph = await api.ephemeralSessionCreate(null)
    expect(eph.ephemeral).toBe(true)

    const jwt = 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMifQ.secretSig'
    const sk = 'sk-proj-secret1234567890'
    const ghp = 'ghp_abcdef1234567890'
    const email = 'private.user@example.com'
    const pem = '-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEF\n-----END PRIVATE KEY-----'

    const preview = await api.chatPreviewRedactedRequest(
      eph.id,
      'model-1',
      `Authorization: Bearer ${jwt}\nkey=${sk} tok=${ghp}\nemail=${email}\n${pem}`,
      true,
    )
    const serialized = JSON.stringify(preview.redactedPreview)
    expect(preview.ephemeral).toBe(true)
    expect(preview.redactedSegments).toBeGreaterThanOrEqual(4)
    expect(serialized).not.toContain(jwt)
    expect(serialized).not.toContain(sk)
    expect(serialized).not.toContain(ghp)
    expect(serialized).not.toContain(email)
    expect(serialized).not.toContain('MIIEvQIBADAN')
  })

  test('临时会话不进入持久会话列表，关闭后立即销毁且重复关闭返回 false', async () => {
    const api = createMockApi()
    const eph = await api.ephemeralSessionCreate(null)
    expect(eph.id.startsWith('ephemeral-')).toBe(true)

    const convs = await api.conversationList()
    expect(convs.some((c) => c.id === eph.id)).toBe(false)

    expect(await api.ephemeralSessionClose(eph.id)).toBe(true)
    expect(await api.ephemeralSessionClose(eph.id)).toBe(false)
  })
})
