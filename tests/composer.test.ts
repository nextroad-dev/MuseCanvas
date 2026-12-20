import { test, expect } from 'bun:test'
import { parseCompositionSpec } from '../src/features/artifact/spec'
import sample from './composer.json'
test('compose visible components and reject duplicate placement', () => {
  const parsed = parseCompositionSpec(JSON.stringify(sample))
  expect(parsed.ok).toBe(true)
  expect(JSON.stringify(parsed)).not.toContain('PRIVATE_TRAY')
  for (const tray of [[], [...sample.tray, ...sample.tray], ['missing']])
    expect(parseCompositionSpec(JSON.stringify({ ...sample, tray })).ok).toBe(false)
})
test('mixed layout, palette and isolated transcript roles', () => {
  const id = sample.tray[0]
  const make = (role: string) => ({
    ...sample,
    components: {
      ...sample.components,
      [id]: { name: '访谈', type: 'ChatSnapshot', props: { messages: [{ role, text: 'hello' }] } },
    },
    tray: [],
    layout: {
      ...sample.layout,
      children: [{ id: 'row', type: 'Grid', columns: 2, children: [...sample.layout.children, { ref: id }] }],
    },
  })
  expect(parseCompositionSpec(JSON.stringify(make('user'))).ok).toBe(true)
  expect(parseCompositionSpec(JSON.stringify(make('system'))).ok).toBe(false)
  expect(parseCompositionSpec(JSON.stringify({ ...sample, theme: { accent: 'url(x)' } })).ok).toBe(false)
})

test('layout alternatives share validated components', () => {
  const variant = { layout: sample.layout, tray: sample.tray, theme: { mode: 'light' } }
  const parsed = parseCompositionSpec(JSON.stringify({ ...sample, variants: { paper: variant } }))
  expect(parsed.ok && parsed.value.variants?.get('paper')?.theme?.mode).toBe('light')
  expect(
    parseCompositionSpec(JSON.stringify({ ...sample, variants: { paper: { ...variant, tray: [] } } })).ok,
  ).toBe(false)
})

test('both shipped guide examples render after assigning permanent component IDs', async () => {
  const guide = await Bun.file(new URL('../src-tauri/skills/artifact/composition.md', import.meta.url)).text()
  const examples = [...guide.matchAll(/```json\s+([\s\S]*?)```/g)]
    .map(([, raw]) => JSON.parse(raw) as Record<string, unknown>)
    .filter((doc) => doc.schemaVersion === 2 && doc.components && typeof doc.components === 'object')
  expect(examples.length).toBeGreaterThanOrEqual(2)
  for (const doc of examples) {
    const components = doc.components as Record<string, unknown>
    const ids = new Map(Object.keys(components).map((name, i) =>
      [name, '01950000-0000-7000-8000-' + String(i + 1).padStart(12, '0')] as const))
    doc.components = Object.fromEntries(Object.entries(components).map(([name, c]) => [ids.get(name)!, c]))
    const layout = doc.layout as { children: Array<{ ref?: string }> }
    for (const child of layout.children) {
      if (child.ref) child.ref = ids.get(child.ref)
    }
    if (Array.isArray(doc.tray)) {
      doc.tray = doc.tray.map((name) => ids.get(String(name)) ?? name)
    }
    const parsed = parseCompositionSpec(JSON.stringify(doc))
    expect(parsed.ok).toBe(true)
  }
})
