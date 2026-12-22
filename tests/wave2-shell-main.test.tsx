import { afterAll, describe, expect, it, mock } from 'bun:test'
import { StrictMode, type ReactElement } from 'react'
import * as actualReactDomClient from 'react-dom/client'
import { App } from '@/App'

const realCreateRoot = actualReactDomClient.createRoot
let captureEnabled = false
const capturedRenders: ReactElement[] = []
const capturedContainers: Array<Element | DocumentFragment> = []

mock.module('react-dom/client', () => ({
  ...actualReactDomClient,
  createRoot(container: Element | DocumentFragment, options?: Parameters<typeof actualReactDomClient.createRoot>[1]) {
    if (!captureEnabled) return realCreateRoot(container, options)
    capturedContainers.push(container)
    const root = realCreateRoot(container, options)
    return {
      ...root,
      render(children: ReactElement) {
        capturedRenders.push(children)
      },
      unmount() {
        return root.unmount()
      },
    }
  },
}))

afterAll(() => {
  captureEnabled = false
})

describe('main bootstrap', () => {
  it('mounts the App inside StrictMode and reduced-motion MotionConfig on #root', async () => {
    const rootEl = document.createElement('div')
    rootEl.id = 'root'
    document.body.appendChild(rootEl)
    captureEnabled = true
    capturedRenders.length = 0
    capturedContainers.length = 0
    try {
      await import('@/main')
      expect(capturedContainers[0]).toBe(rootEl)
      expect(capturedRenders.length).toBe(1)
      const tree = capturedRenders[0]!
      expect(tree.type).toBe(StrictMode)
      const motion = tree.props.children as ReactElement<{ reducedMotion: string; children: ReactElement }>
      expect(motion.props.reducedMotion).toBe('user')
      expect(motion.props.children.type).toBe(App)
    } finally {
      captureEnabled = false
      rootEl.remove()
    }
  })
})
