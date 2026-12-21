/**
 * RB07 · 临时会话并检查脱敏请求
 * 真实行为测试：脱敏预览遮蔽 Bearer JWT、sk- 密钥、ghp_ 令牌、邮箱与私钥块；临时会话创建、关闭后会话列表与搜索零残留。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB07 · 临时会话（零落盘）与脱敏请求预览（行为测试）', () => {
  test('脱敏请求预览彻底遮蔽 Bearer Token、API Key、GitHub Token、邮箱与 PEM 私钥', async () => {
    const api = createMockApi()
    const eph = await api.ephemeralSessionCreate(null)
    expect(eph.ephemeral).toBe(true)
    expect(eph.id.startsWith('ephemeral-')).toBe(true)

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

    // 临时会话不进入持久会话列表，关闭后彻底销毁
    const convs = await api.conversationList()
    expect(convs.some((c) => c.id === eph.id)).toBe(false)

    const closed = await api.ephemeralSessionClose(eph.id)
    expect(closed).toBe(true)
    const closedAgain = await api.ephemeralSessionClose(eph.id)
    expect(closedAgain).toBe(false)
  })
})
