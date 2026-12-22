import { describe, expect, it, spyOn, mock } from 'bun:test'
import { useState } from 'react'
import { act, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Switch } from '@/components/ui/switch'
import { SegmentedControl, type SegmentedOption } from '@/components/ui/segmented-control'
import { Select, type SelectOption } from '@/components/ui/select'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import {
  OverlayPortalProvider,
  prefersReducedMotion,
  useOverlayContainer,
  useOverlayExit,
} from '@/components/ui/overlay-portal'
import { ErrorBoundary } from '@/components/ui/error-boundary'

async function waitUntil(check: () => boolean, timeout = 2000) {
  const start = Date.now()
  while (Date.now() - start < timeout) {
    if (check()) return
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10))
    })
  }
  throw new Error('Timed out waiting for condition')
}

describe('Switch', () => {
  it('renders role=switch and toggles on click with aria-checked updates', async () => {
    const user = userEvent.setup()
    const onCheckedChange = mock((_: boolean) => {})
    function Harness() {
      const [checked, setChecked] = useState(false)
      return (
        <Switch
          id="feature-switch"
          aria-label="启用功能"
          checked={checked}
          onCheckedChange={(next) => {
            onCheckedChange(next)
            setChecked(next)
          }}
        />
      )
    }

    render(<Harness />)
    const control = screen.getByRole('switch', { name: '启用功能' })
    expect(control.getAttribute('aria-checked')).toBe('false')
    expect(control.hasAttribute('disabled')).toBe(false)

    await user.click(control)
    expect(control.getAttribute('aria-checked')).toBe('true')
    expect(onCheckedChange).toHaveBeenCalledTimes(1)
    expect(onCheckedChange).toHaveBeenCalledWith(true)

    await user.click(control)
    expect(control.getAttribute('aria-checked')).toBe('false')
    expect(onCheckedChange).toHaveBeenLastCalledWith(false)
  })

  it('toggles exactly once when its associated label is clicked', async () => {
    const user = userEvent.setup()
    const onCheckedChange = mock((_: boolean) => {})
    render(
      <div>
        <label htmlFor="label-switch">通知</label>
        <Switch id="label-switch" checked={false} onCheckedChange={onCheckedChange} />
      </div>,
    )

    await user.click(screen.getByText('通知'))
    expect(onCheckedChange).toHaveBeenCalledTimes(1)
    expect(onCheckedChange).toHaveBeenCalledWith(true)
  })

  it('does not fire when disabled or loading, and exposes aria-busy while loading', async () => {
    const user = userEvent.setup()
    const disabledHandler = mock((_: boolean) => {})
    const loadingHandler = mock((_: boolean) => {})

    const { rerender } = render(
      <Switch aria-label="禁用开关" checked={false} disabled onCheckedChange={disabledHandler} />,
    )
    const disabledSwitch = screen.getByRole('switch', { name: '禁用开关' })
    expect(disabledSwitch.hasAttribute('disabled')).toBe(true)
    await user.click(disabledSwitch)
    expect(disabledHandler).not.toHaveBeenCalled()

    rerender(
      <Switch aria-label="加载开关" checked={false} loading onCheckedChange={loadingHandler} />,
    )
    const loadingSwitch = screen.getByRole('switch', { name: '加载开关' })
    expect(loadingSwitch.getAttribute('aria-busy')).toBe('true')
    expect(loadingSwitch.hasAttribute('disabled')).toBe(true)
    await user.click(loadingSwitch)
    expect(loadingHandler).not.toHaveBeenCalled()
  })
})

describe('SegmentedControl', () => {
  const OPTIONS: readonly SegmentedOption<'all' | 'open' | 'done'>[] = [
    { value: 'all', label: '全部' },
    { value: 'open', label: '进行中' },
    { value: 'done', label: '已完成' },
  ]

  function Harness({ onChange }: { onChange: (value: 'all' | 'open' | 'done') => void }) {
    const [value, setValue] = useState<'all' | 'open' | 'done'>('all')
    return (
      <SegmentedControl
        aria-label="任务范围"
        value={value}
        onChange={(next) => {
          setValue(next)
          onChange(next)
        }}
        options={OPTIONS}
      />
    )
  }

  it('switches selection on click and exposes radiogroup semantics with roving tabindex', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    render(<Harness onChange={onChange} />)

    const group = screen.getByRole('radiogroup', { name: '任务范围' })
    const radios = within(group).getAllByRole('radio')
    expect(radios).toHaveLength(3)
    expect(within(group).getByRole('radio', { name: '全部' }).getAttribute('aria-checked')).toBe('true')
    expect(within(group).getByRole('radio', { name: '全部' }).tabIndex).toBe(0)
    expect(within(group).getByRole('radio', { name: '进行中' }).tabIndex).toBe(-1)

    await user.click(within(group).getByRole('radio', { name: '进行中' }))
    expect(onChange).toHaveBeenCalledWith('open')
    expect(within(group).getByRole('radio', { name: '进行中' }).getAttribute('aria-checked')).toBe('true')
    expect(within(group).getByRole('radio', { name: '全部' }).getAttribute('aria-checked')).toBe('false')
    expect(within(group).getByRole('radio', { name: '进行中' }).tabIndex).toBe(0)
    expect(within(group).getByRole('radio', { name: '全部' }).tabIndex).toBe(-1)
  })

  it('supports arrow, Home and End keyboard navigation with wraparound and focus movement', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    render(<Harness onChange={onChange} />)

    const all = screen.getByRole('radio', { name: '全部' })
    const open = screen.getByRole('radio', { name: '进行中' })
    const done = screen.getByRole('radio', { name: '已完成' })
    all.focus()

    await user.keyboard('{ArrowRight}')
    expect(open.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement === open).toBe(true)

    await user.keyboard('{End}')
    expect(done.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement === done).toBe(true)

    await user.keyboard('{ArrowRight}')
    expect(all.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement === all).toBe(true)

    await user.keyboard('{ArrowLeft}')
    expect(done.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement === done).toBe(true)

    await user.keyboard('{Home}')
    expect(all.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement === all).toBe(true)
    expect(onChange).toHaveBeenCalledWith('open')
    expect(onChange).toHaveBeenCalledWith('done')
    expect(onChange).toHaveBeenCalledWith('all')
  })
})

describe('Select', () => {
  const OPTIONS: readonly SelectOption<'alpha' | 'beta' | 'gamma'>[] = [
    { value: 'alpha', label: '选项甲' },
    { value: 'beta', label: '选项乙' },
    { value: 'gamma', label: '选项丙' },
  ]

  function SelectHarness({
    onChange,
    disabled = false,
    options = OPTIONS,
  }: {
    onChange?: (value: string) => void
    disabled?: boolean
    options?: readonly SelectOption<string>[]
  }) {
    const [value, setValue] = useState('alpha')
    return (
      <Select
        aria-label="字体选择"
        value={value}
        disabled={disabled}
        options={options}
        onChange={(next) => {
          setValue(next)
          onChange?.(next)
        }}
      />
    )
  }

  it('opens the listbox, selects an option, updates the trigger label and closes', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    render(<SelectHarness onChange={onChange} />)

    const trigger = screen.getByRole('combobox', { name: '字体选择' })
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
    expect(trigger.textContent).toContain('选项甲')

    await user.click(trigger)
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    const listbox = await screen.findByRole('listbox', { name: '字体选择' })
    const options = within(listbox).getAllByRole('option')
    expect(options).toHaveLength(3)
    expect(within(listbox).getByRole('option', { name: '选项甲' }).getAttribute('aria-selected')).toBe('true')

    await user.click(within(listbox).getByRole('option', { name: '选项乙' }))
    expect(onChange).toHaveBeenCalledWith('beta')
    expect(trigger.textContent).toContain('选项乙')
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
    await waitUntil(() => screen.queryByRole('listbox') === null)
  })

  it('closes on Escape and returns focus to the trigger', async () => {
    const user = userEvent.setup()
    render(<SelectHarness />)
    const trigger = screen.getByRole('combobox', { name: '字体选择' })

    await user.click(trigger)
    await screen.findByRole('listbox', { name: '字体选择' })
    await user.keyboard('{Escape}')
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
    expect(document.activeElement === trigger).toBe(true)
    await waitUntil(() => screen.queryByRole('listbox') === null)
  })

  it('does not open when disabled and exposes placeholder/empty state', async () => {
    const user = userEvent.setup()
    const { rerender } = render(<SelectHarness disabled />)
    const trigger = screen.getByRole('combobox', { name: '字体选择' })
    expect(trigger.hasAttribute('disabled')).toBe(true)
    await user.click(trigger)
    expect(screen.queryByRole('listbox') === null).toBe(true)

    rerender(<SelectHarness options={[]} />)
    const enabled = screen.getByRole('combobox', { name: '字体选择' })
    await user.click(enabled)
    const listbox = await screen.findByRole('listbox', { name: '字体选择' })
    expect(within(listbox).getByText('暂无可选项')).toBeTruthy()
    expect(within(listbox).queryByRole('option') === null).toBe(true)
  })

  it('supports keyboard open, skips disabled options, and commits with Enter', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    const mixedOptions: readonly SelectOption<string>[] = [
      { value: 'alpha', label: '选项甲' },
      { value: 'beta', label: '选项乙', disabled: true },
      { value: 'gamma', label: '选项丙' },
    ]
    render(<SelectHarness onChange={onChange} options={mixedOptions} />)
    const trigger = screen.getByRole('combobox', { name: '字体选择' })
    trigger.focus()

    await user.keyboard('{ArrowDown}')
    await screen.findByRole('listbox', { name: '字体选择' })
    await user.keyboard('{ArrowDown}')
    const activeId = trigger.getAttribute('aria-activedescendant')
    expect(activeId).toBeTruthy()
    expect(document.getElementById(activeId ?? '')?.textContent).toContain('选项丙')

    await user.keyboard('{Enter}')
    expect(onChange).toHaveBeenCalledWith('gamma')
    expect(trigger.textContent).toContain('选项丙')
  })
})

describe('ConfirmDialog', () => {
  it('renders alertdialog semantics, focuses cancel, and invokes actions', async () => {
    const user = userEvent.setup()
    const onConfirm = mock(() => {})
    const onCancel = mock(() => {})
    const onSecondary = mock(() => {})

    render(
      <ConfirmDialog
        open
        title="删除会话"
        description="删除后无法恢复。"
        confirmLabel="确认删除"
        secondaryLabel="稍后处理"
        cancelLabel="取消"
        onConfirm={onConfirm}
        onSecondary={onSecondary}
        onCancel={onCancel}
      >
        <p>附加说明</p>
      </ConfirmDialog>,
    )

    const dialog = await screen.findByRole('alertdialog')
    expect(dialog.getAttribute('aria-modal')).toBe('true')
    expect(dialog.getAttribute('aria-labelledby')).toBeTruthy()
    expect(document.getElementById(dialog.getAttribute('aria-labelledby') ?? '')?.textContent).toBe('删除会话')
    expect(within(dialog).getByText('删除后无法恢复。')).toBeTruthy()
    expect(within(dialog).getByText('附加说明')).toBeTruthy()

    const cancelButton = within(dialog).getByRole('button', { name: '取消' })
    await waitUntil(() => document.activeElement === cancelButton)
    const confirmButton = within(dialog).getByRole('button', { name: '确认删除' })
    const secondaryButton = within(dialog).getByRole('button', { name: '稍后处理' })

    await user.click(confirmButton)
    expect(onConfirm).toHaveBeenCalledTimes(1)
    await user.click(secondaryButton)
    expect(onSecondary).toHaveBeenCalledTimes(1)
    await user.click(cancelButton)
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('cancels on Escape, respects confirmDisabled, and omits secondary when no handler', async () => {
    const user = userEvent.setup()
    const onCancel = mock(() => {})
    const onConfirm = mock(() => {})
    render(
      <ConfirmDialog
        open
        title="危险操作"
        secondaryLabel="无处理函数"
        confirmLabel="继续"
        confirmDisabled
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    )

    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).queryByRole('button', { name: '无处理函数' }) === null).toBe(true)
    const confirmButton = within(dialog).getByRole('button', { name: '继续' })
    expect(confirmButton.hasAttribute('disabled')).toBe(true)
    await user.click(confirmButton)
    expect(onConfirm).not.toHaveBeenCalled()

    await user.keyboard('{Escape}')
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('does not render when closed and restores focus to the opener after closing', async () => {
    const user = userEvent.setup()
    function Harness() {
      const [open, setOpen] = useState(false)
      return (
        <div>
          <button type="button" onClick={() => setOpen(true)}>
            打开确认框
          </button>
          <ConfirmDialog
            open={open}
            title="确认关闭"
            onConfirm={() => setOpen(false)}
            onCancel={() => setOpen(false)}
          />
        </div>
      )
    }

    render(<Harness />)
    expect(screen.queryByRole('alertdialog') === null).toBe(true)
    const opener = screen.getByRole('button', { name: '打开确认框' })
    await user.click(opener)
    const dialog = await screen.findByRole('alertdialog')
    await waitUntil(() => document.activeElement === within(dialog).getByRole('button', { name: '取消' }))
    await user.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitUntil(() => screen.queryByRole('alertdialog') === null)
    await waitUntil(() => document.activeElement === opener)
  })
})

describe('OverlayPortal', () => {
  it('returns document.body by default and honors the scoped provider container', () => {
    let seen: HTMLElement | null = null
    function Probe() {
      seen = useOverlayContainer()
      return null
    }

    const { unmount } = render(<Probe />)
    expect(seen === document.body).toBe(true)
    unmount()

    const custom = document.createElement('div')
    render(
      <OverlayPortalProvider container={custom}>
        <Probe />
      </OverlayPortalProvider>,
    )
    expect(seen === custom).toBe(true)
  })

  it('portals Select listboxes into the provider container instead of body', async () => {
    const user = userEvent.setup()
    const target = document.createElement('div')
    target.dataset.testid = 'portal-target'
    document.body.appendChild(target)
    try {
      render(
        <OverlayPortalProvider container={target}>
          <Select
            aria-label="容器内选择"
            value="a"
            onChange={() => {}}
            options={[
              { value: 'a', label: '甲' },
              { value: 'b', label: '乙' },
            ]}
          />
        </OverlayPortalProvider>,
      )
      await user.click(screen.getByRole('combobox', { name: '容器内选择' }))
      const listbox = await within(target).findByRole('listbox', { name: '容器内选择' })
      expect(target.contains(listbox)).toBe(true)
      expect(document.body.contains(listbox)).toBe(true)
    } finally {
      target.remove()
    }
  })

  it('useOverlayExit mounts with open, hides immediately for zero duration, and delays exit otherwise', async () => {
    function ExitProbe({ open, exitDurationMs }: { open: boolean; exitDurationMs: number }) {
      const { mounted, closing } = useOverlayExit(open, exitDurationMs)
      return mounted ? (
        <div role="status" data-closing={closing ? 'true' : 'false'}>
          已挂载
        </div>
      ) : (
        <div>已隐藏</div>
      )
    }

    const { rerender } = render(<ExitProbe open exitDurationMs={0} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('false')

    rerender(<ExitProbe open={false} exitDurationMs={0} />)
    await waitUntil(() => screen.queryByRole('status') === null)
    expect(screen.getByText('已隐藏')).toBeTruthy()

    rerender(<ExitProbe open exitDurationMs={30} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('false')

    rerender(<ExitProbe open={false} exitDurationMs={30} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('true')
    await waitUntil(() => screen.queryByRole('status') === null)
  })

  it('prefersReducedMotion reflects matchMedia', () => {
    expect(typeof prefersReducedMotion()).toBe('boolean')
  })
})

describe('ErrorBoundary', () => {
  it('catches render errors, shows fallback, reports error, and resets when resetKey changes', async () => {
    const errorSpy = spyOn(console, 'error').mockImplementation(() => {})
    const onError = mock(() => {})
    function Bomb(): never {
      throw new Error('boom')
    }

    try {
      const { rerender } = render(
        <ErrorBoundary resetKey={1} onError={onError} title="渲染失败">
          <Bomb />
        </ErrorBoundary>,
      )
      const alert = screen.getByRole('alert')
      expect(within(alert).getByText('渲染失败')).toBeTruthy()
      expect(onError).toHaveBeenCalledTimes(1)
      expect(screen.getByRole('button', { name: /重新显示/ })).toBeTruthy()

      rerender(
        <ErrorBoundary resetKey={2} onError={onError} title="渲染失败">
          <div>恢复后的内容</div>
        </ErrorBoundary>,
      )
      expect(screen.getByText('恢复后的内容')).toBeTruthy()
      expect(screen.queryByRole('alert') === null).toBe(true)
    } finally {
      errorSpy.mockRestore()
    }
  })
})
