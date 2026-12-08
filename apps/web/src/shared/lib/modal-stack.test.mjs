import assert from 'node:assert/strict'
import { test } from 'node:test'
import { modalStack } from './modal-stack.ts'

class ElementFixture {
  constructor({ inert = false, kind = '', exempt = false, children = [] } = {}) {
    Object.assign(this, { inert, kind, exempt, children, focusCalls: [] })
  }
  contains(element) { return element === this || this.children.some((child) => child.contains(element)) }
  hasAttribute(name) { return name === 'data-inert-exempt' && this.exempt }
  focus(options) { this.focusCalls.push(options) }
  matches(selector) { return selector.split(', ').includes(this.kind) }
}

function viewport(t) {
  const listeners = new Map(), removed = []
  const browser = {
    innerWidth: 1250,
    addEventListener(type, listener) { listeners.set(type, listener) },
    removeEventListener(type, listener) { removed.push(type); assert.equal(listener, listeners.get(type)); listeners.delete(type) },
  }
  const background = new ElementFixture()
  const exempt = new ElementFixture({ exempt: true })
  const inert = new ElementFixture({ inert: true })
  const outer = new ElementFixture()
  const inner = new ElementFixture()
  const style = { overflow: 'auto', paddingRight: '2px' }
  const body = { style, children: [background, exempt, inert, outer, { tagName: 'SCRIPT' }] }
  const doc = { body, documentElement: { clientWidth: 1200 }, contains: (element) => body.children.includes(element) }
  for (const [key, value] of Object.entries({ window: browser, document: doc, HTMLElement: ElementFixture, Element: ElementFixture })) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key)
    Object.defineProperty(globalThis, key, { configurable: true, value })
    t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key])
  }
  return { body, background, exempt, inert, inner, outer, listeners, removed }
}

test('nested modals lock scroll, preserve inert snapshots, and restore their invoking focus', (t) => {
  assert.equal(modalStack.top(), null)
  const f = viewport(t)
  const closeOuter = modalStack.push({ id: 'outer', getRoot: () => f.outer, getDialog: () => f.outer, onClose: () => {}, restoreFocusElement: f.background })
  assert.equal(modalStack.isTop('outer'), true)
  assert.equal(f.background.inert, true)
  assert.equal(f.exempt.inert, false)
  assert.deepEqual(f.body.style, { overflow: 'hidden', paddingRight: '50px' })
  f.body.children.push(f.inner)
  const closeInner = modalStack.push({ id: 'inner', getRoot: () => f.inner, getDialog: () => f.inner, onClose: () => {}, restoreFocusElement: f.outer })
  assert.equal(modalStack.top().id, 'inner')
  assert.equal(f.outer.inert, true)
  assert.equal(f.listeners.size, 1)
  closeInner()
  assert.equal(f.outer.inert, false)
  assert.equal(f.background.inert, true)
  assert.deepEqual(f.outer.focusCalls, [{ preventScroll: true }])
  closeOuter()
  closeOuter()
  assert.equal(f.background.inert, false)
  assert.equal(f.inert.inert, true)
  assert.equal(f.exempt.inert, false)
  assert.deepEqual(f.background.focusCalls, [{ preventScroll: true }])
  assert.deepEqual(f.body.style, { overflow: 'auto', paddingRight: '2px' })
  assert.deepEqual(f.removed, ['keydown'])
  assert.equal(modalStack.top(), null)
})

test('keyboard navigation respects consumed events, text entry, and only the top modal', (t) => {
  const f = viewport(t)
  const actions = []
  const closeOuter = modalStack.push({ id: 'outer', getRoot: () => f.outer, getDialog: () => f.outer, onClose: () => actions.push('outside') })
  f.body.children.push(f.inner)
  const closeInner = modalStack.push({
    id: 'inner', getRoot: () => f.inner, getDialog: () => null,
    onClose: () => actions.push('close'), onNavigate: (direction) => actions.push(direction),
  })
  const emit = (key, details = {}) => {
    const event = { key, consumed: 0, preventDefault() { this.consumed++ }, stopPropagation() { this.consumed++ }, ...details }
    f.listeners.get('keydown')(event)
    return event.consumed
  }
  assert.equal(emit('Escape', { defaultPrevented: true }), 0)
  assert.equal(emit('Escape', { isComposing: true }), 0)
  assert.equal(emit('ArrowLeft', { target: new ElementFixture({ kind: 'input' }) }), 0)
  assert.equal(emit('Tab'), 0)
  assert.equal(emit('ArrowLeft'), 2)
  assert.equal(emit('ArrowRight'), 2)
  assert.equal(emit('Escape'), 2)
  assert.deepEqual(actions, ['previous', 'next', 'close'])
  closeInner()
  assert.equal(emit('ArrowLeft'), 0)
  assert.equal(emit('Escape'), 2)
  assert.deepEqual(actions, ['previous', 'next', 'close', 'outside'])
  closeOuter()
})
