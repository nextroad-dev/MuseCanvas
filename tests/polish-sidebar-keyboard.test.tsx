import { afterEach, beforeEach, describe, expect, it, spyOn } from 'bun:test'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Sidebar } from '@/features/sidebar/sidebar'
import { api } from '@/lib/backend'
import type { Conversation } from '@/lib/contract'
import { __setStoreApiForTest, getState } from '@/state/store'

const spies: Array<{ mockRestore: () => void }> = []

beforeEach(() => {
  __setStoreApiForTest(null)
  Object.assign(getState(), {
    conversations: [{
      id: 'keyboard-conversation',
      title: '键盘操作会话',
      projectId: null,
      systemPromptMode: 'inherit',
      systemPromptOverride: null,
      contextBudgetTokens: null,
      preferredModelId: null,
      toolApprovalPolicy: 'ask',
      webSearchEnabled: true,
      archived: false,
      archivedAt: null,
      createdAt: Date.now(),
      updatedAt: Date.now(),
    } satisfies Conversation],
    activeId: null,
    conversationsLoaded: true,
    loadError: null,
    settingsOpen: false,
    inflight: {},
    messages: {},
    projects: [],
  })
  spies.push(
    spyOn(api, 'smartFilterList').mockResolvedValue([]),
    spyOn(api, 'messageListFavorites').mockResolvedValue([]),
    spyOn(api, 'conversationListTrash').mockResolvedValue([]),
  )
})

afterEach(() => {
  while (spies.length > 0) spies.pop()?.mockRestore()
})

async function selectForBatch() {
  const user = userEvent.setup()
  render(<Sidebar collapsed={false} />)
  await user.click(screen.getByRole('button', { name: '批量管理' }))
  await user.click(screen.getByLabelText('选择会话 键盘操作会话'))
  return user
}

describe('sidebar batch keyboard accessibility', () => {
  it('moves toolbar focus in both directions, wraps, and preserves unrelated keys', async () => {
    await selectForBatch()
    const toolbar = screen.getByRole('toolbar', { name: '批量操作' })
    const buttons = within(toolbar).getAllByRole('button')
    buttons[0].focus()

    expect(fireEvent.keyDown(buttons[0], { key: 'ArrowRight' })).toBe(false)
    expect(document.activeElement).toBe(buttons[1])
    fireEvent.keyDown(buttons[1], { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(buttons[0])
    fireEvent.keyDown(buttons[0], { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(buttons.at(-1))
    fireEvent.keyDown(buttons.at(-1)!, { key: 'ArrowRight' })
    expect(document.activeElement).toBe(buttons[0])

    expect(fireEvent.keyDown(buttons[0], { key: 'ArrowDown' })).toBe(true)
    expect(document.activeElement).toBe(buttons[0])
    const outside = screen.getByRole('button', { name: '完成批量管理' })
    outside.focus()
    expect(fireEvent.keyDown(toolbar, { key: 'ArrowRight' })).toBe(true)
    expect(document.activeElement).toBe(outside)
  })

  it('keeps Tab and Shift+Tab inside the batch dialog and restores its opener', async () => {
    const user = await selectForBatch()
    const opener = screen.getByRole('button', { name: '打标签' })
    opener.focus()
    await user.click(opener)
    const dialog = await screen.findByRole('dialog', { name: '批量标签' })
    const input = within(dialog).getByLabelText('批量标签名称')
    await waitFor(() => expect(document.activeElement).toBe(input))
    fireEvent.change(input, { target: { value: '键盘标签' } })
    const submit = within(dialog).getByRole('button', { name: '应用标签' })

    input.focus()
    expect(fireEvent.keyDown(input, { key: 'Tab', shiftKey: true })).toBe(false)
    expect(document.activeElement).toBe(submit)
    expect(fireEvent.keyDown(submit, { key: 'Tab' })).toBe(false)
    expect(document.activeElement).toBe(input)

    // Recover the focus trap if another control takes focus while the dialog is open.
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab' })
    expect(document.activeElement).toBe(input)
    opener.focus()
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(submit)

    await act(async () => { fireEvent.keyDown(window, { key: 'Escape' }) })
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '批量标签' })).toBeNull())
    expect(document.activeElement?.getAttribute('aria-label')).toBe('打标签')
    expect((screen.getByLabelText('选择会话 键盘操作会话') as HTMLInputElement).checked).toBe(true)
  })

  it('focuses the pending dialog when all controls are disabled and permits retry after failure', async () => {
    let rejectRequest!: (reason: Error) => void
    const request = new Promise<never>((_resolve, reject) => { rejectRequest = reject })
    const batch = spyOn(api, 'conversationBatchAction').mockReturnValueOnce(request)
    spies.push(batch)
    const user = await selectForBatch()
    await user.click(screen.getByRole('button', { name: '打标签' }))
    const dialog = await screen.findByRole('dialog', { name: '批量标签' })
    fireEvent.change(within(dialog).getByLabelText('批量标签名称'), { target: { value: '标签' } })
    await user.click(within(dialog).getByRole('button', { name: '应用标签' }))
    await waitFor(() => expect(dialog.getAttribute('aria-busy')).toBe('true'))
    expect(batch).toHaveBeenCalledTimes(1)
    expect(dialog.querySelectorAll('input:not(:disabled), select:not(:disabled), button:not(:disabled)').length).toBe(0)
    expect(fireEvent.keyDown(window, { key: 'Tab' })).toBe(false)
    expect(document.activeElement).toBe(dialog)
    await act(async () => { fireEvent.keyDown(window, { key: 'Escape' }) })
    expect(screen.getByRole('dialog', { name: '批量标签' })).toBe(dialog)

    await act(async () => { rejectRequest(new Error('连接中断')) })
    await waitFor(() => expect(dialog.getAttribute('aria-busy')).toBe('false'))
    expect(within(dialog).getByRole('status').textContent).toContain('连接中断')
    expect((within(dialog).getByRole('button', { name: '应用标签' }) as HTMLButtonElement).disabled).toBe(false)
    await act(async () => { fireEvent.keyDown(window, { key: 'Escape' }) })
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '批量标签' })).toBeNull())
  })
})
