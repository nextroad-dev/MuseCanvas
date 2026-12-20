import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const ROOT = process.cwd()

function readSrc(...segments: string[]): string {
  return readFileSync(join(ROOT, ...segments), 'utf8').replace(/\r\n/g, '\n')
}

describe('输入框重做：边缘变色流光动画与令牌规范', () => {
  const css = readSrc('src', 'styles', 'globals.css')

  it('声明 @property 角度插值与旋转关键帧，且基于语义令牌衍生亮暗两套流光色', () => {
    expect(css).toContain('@property --composer-border-angle')
    expect(css).toContain('@keyframes mc-composer-border-rotate')
    expect(css).toContain('--composer-stream-c1: color-mix(in srgb, var(--color-info-hover)')
    expect(css).toContain('--composer-stream-c2: color-mix(in srgb, var(--color-accent)')
    expect(css).toContain('--composer-stream-c3: color-mix(in srgb, var(--color-warning-hover)')
    expect(css).toContain('--composer-stream-c4: color-mix(in srgb, var(--color-danger)')
    expect(css).toContain('--composer-stream-c1: color-mix(in srgb, var(--color-info) 92%, transparent);')
  })

  it('使用跨平台掩膜描边与底层微光，且不对 composer-shell 设置 overflow: hidden', () => {
    expect(css).toContain('.composer-frame')
    expect(css).toContain('.composer-stream-halo')
    expect(css).toContain('.composer-shell::before')
    expect(css).toContain('-webkit-mask-composite: xor;')
    expect(css).toContain('mask-composite: exclude;')
    expect(css).toContain(".composer-frame[data-streaming='true'] .composer-shell::before")
    expect(css).toContain(".composer-frame[data-streaming='true'] .composer-stream-halo")

    const shellBlockStart = css.indexOf('.composer-shell {')
    const shellBlockEnd = css.indexOf('}', shellBlockStart)
    const shellBlock = css.slice(shellBlockStart, shellBlockEnd)
    expect(shellBlock).not.toContain('overflow: hidden')
  })

  it('为减弱动态效果与极窄容器提供静态降级与紧凑 TPS 规则', () => {
    expect(css).toContain(".composer-frame[data-streaming='true'] .composer-shell::before {\n    --composer-border-angle: 45deg;\n    animation: none;\n  }")
    expect(css).toContain('.composer-tps-indicator')
    expect(css).toContain('@container (max-width: 390px)')
    expect(css).toContain('.composer-tps-unit-short')
  })
})

describe('输入框重做：移除顶部文字条并将实时 TPS 移至停止按钮左侧', () => {
  const chatPane = readSrc('src', 'features', 'chat', 'chat-pane.tsx')
  const composerStart = chatPane.indexOf('function Composer(')
  const composerSrc = chatPane.slice(composerStart)

  it('composerTps 仅读取当前流式 liveTps，不回退到上一条历史消息', () => {
    const tpsStart = chatPane.indexOf('const composerTps = useMemo(')
    const tpsEnd = chatPane.indexOf('const noModels =', tpsStart)
    const tpsBlock = chatPane.slice(tpsStart, tpsEnd)
    expect(tpsBlock).toContain('liveInflight?.liveTps != null')
    expect(tpsBlock).not.toContain('msg.usage?.tps')
  })

  it('移除顶部可见的「正在生成回复」文字栏，仅保留 sr-only 无障碍播报', () => {
    expect(composerSrc).not.toContain('<span>正在生成回复</span>')
    expect(composerSrc).toContain('className="sr-only" role="status" aria-live="polite"')
    expect(composerSrc).toContain("data-streaming={isGenerating ? 'true' : undefined}")
    expect(composerSrc).toContain('composer-stream-halo')
  })

  it('将 TPS 指标置于工具栏右侧操作组内、停止生成按钮紧左侧', () => {
    const toolbarStart = composerSrc.indexOf('className="composer-toolbar')
    const toolbarSrc = composerSrc.slice(toolbarStart)
    const tpsIdx = toolbarSrc.indexOf('composer-tps-indicator')
    const stopIdx = toolbarSrc.indexOf('aria-label="停止生成"')
    expect(tpsIdx).toBeGreaterThan(-1)
    expect(stopIdx).toBeGreaterThan(tpsIdx)
  })
})
