import { expect, test } from 'bun:test'
import { effectiveModelId } from '@/state/store'
import type { Conversation, Message, Model, Provider } from '@/lib/contract'

const state = {
  activeId: null,
  selectedModelId: null,
  providers: [{ id: 'p', enabled: true } as Provider],
  models: { p: [{ id: 'one' }, { id: 'two' }] as Model[] },
  preferences: { defaultModelId: 'one' },
  conversations: [{ id: 'old', preferredModelId: 'one' }, { id: 'gone', preferredModelId: 'deleted' }] as Conversation[],
  messages: { legacy: [{ role: 'assistant', modelId: 'one' }] as Message[] },
}

test('new chats only restore an available manual choice', () => {
  expect(effectiveModelId(state)).toBeNull()
  expect(effectiveModelId({ ...state, selectedModelId: 'two' })).toBe('two')
  expect(effectiveModelId({ ...state, selectedModelId: 'deleted' })).toBeNull()
  expect(effectiveModelId({ ...state, selectedModelId: 'two', providers: [] })).toBeNull()
})

test('a targeted conversation keeps its own model and never substitutes a missing one', () => {
  const current = { ...state, selectedModelId: 'two' }
  expect(effectiveModelId(current, 'old')).toBe('one')
  expect(effectiveModelId(current, 'legacy')).toBe('one')
  expect(effectiveModelId(current, 'gone')).toBeNull()
})
