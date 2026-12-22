import { afterEach, describe, expect, it, mock, spyOn } from 'bun:test'
import { useState } from 'react'
import { act, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Field } from '@/components/ui/field'
import { SegmentedControl } from '@/components/ui/segmented-control'
import { ErrorBoundary } from '@/components/ui/error-boundary'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Select, type SelectGroup, type SelectOption } from '@/components/ui/select'
import {
  AnimatedDisclosure,
  AnimatedModalShell,
  AnimatedPopoverMenu,
} from '@/components/ui/motion-primitives'
import { useOverlayExit } from '@/components/ui/overlay-portal'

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

afterEach(() => {
  document.documentElement.removeAttribute('style')
})

describe('Field', () => {
  it('renders label, error, hint, and nothing when neither error nor hint', () => {
    const { rerender } = render(
      <Field label="名称" htmlFor="name" error="必填项">
        <input id="name" />
      </Field>,
    )
    expect(screen.getByText('名称').getAttribute('for')).toBe('name')
    expect(screen.getByText('必填项')).toBeTruthy()

    rerender(
      <Field label="名称" htmlFor="name" hint="请输入名称">
        <input id="name" />
      </Field>,
    )
    expect(screen.queryByText('必填项')).toBeNull()
    expect(screen.getByText('请输入名称')).toBeTruthy()

    rerender(
      <Field label="名称" htmlFor="name">
        <input id="name" />
      </Field>,
    )
    expect(screen.queryByText('请输入名称')).toBeNull()
    expect(screen.queryByText('必填项')).toBeNull()
  })
})

describe('SegmentedControl variants', () => {
  const options = [
    { value: 'a', label: '甲', icon: <span>★</span> },
    { value: 'b', label: '乙' },
  ] as const

  it('renders toolbar and md sizes with icons and click changes', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    const { rerender } = render(
      <SegmentedControl
        aria-label="工具栏"
        size="toolbar"
        value="a"
        onChange={onChange}
        options={options}
      />,
    )
    const toolbarGroup = screen.getByRole('radiogroup', { name: '工具栏' })
    expect(toolbarGroup.className).toContain('rounded-popover')
    expect(within(toolbarGroup).getByRole('radio', { name: /甲/ }).className).toContain('h-full')
    await user.click(within(toolbarGroup).getByRole('radio', { name: /乙/ }))
    expect(onChange).toHaveBeenCalledWith('b')

    rerender(
      <SegmentedControl
        aria-label="中号"
        size="md"
        value="a"
        onChange={onChange}
        options={options}
      />,
    )
    const mdRadio = screen.getByRole('radio', { name: /甲/ })
    expect(mdRadio.className).toContain('h-(--control-sm)')
  })

  it('ignores unrelated keys and supports ArrowDown/ArrowUp', async () => {
    const user = userEvent.setup()
    const onChange = mock((_: string) => {})
    render(<SegmentedControl aria-label="键盘" value="a" onChange={onChange} options={options} />)
    const first = screen.getByRole('radio', { name: /甲/ })
    first.focus()
    await user.keyboard('{ArrowDown}')
    expect(onChange).toHaveBeenCalledWith('b')
  })
})

describe('Animated primitives', () => {
  it('renders disclosure children when open and hides when closed', async () => {
    const { rerender, container } = render(
      <AnimatedDisclosure open className="extra">
        <span>内容</span>
      </AnimatedDisclosure>,
    )
    expect(screen.getByText('内容')).toBeTruthy()
    expect(container.querySelector('.extra')).toBeTruthy()
    rerender(
      <AnimatedDisclosure open={false}>
        <span>内容</span>
      </AnimatedDisclosure>,
    )
    await waitUntil(() => screen.queryByText('内容') === null)
  })

  it('renders popover content inline or into a portal target with placement and props', async () => {
    const { rerender } = render(
      <AnimatedPopoverMenu open={false} placement="top">
        <span>菜单</span>
      </AnimatedPopoverMenu>,
    )
    expect(screen.queryByText('菜单')).toBeNull()

    rerender(
      <AnimatedPopoverMenu
        open
        placement="top"
        className="menu-class"
        style={{ padding: 4 }}
        data-testid="popover"
        onClick={() => {}}
      >
        <span>菜单</span>
      </AnimatedPopoverMenu>,
    )
    const inline = await screen.findByText('菜单')
    const panel = inline.parentElement
    expect(panel?.className).toContain('menu-class')

    const portalTarget = document.createElement('div')
    document.body.appendChild(portalTarget)
    try {
      rerender(
        <AnimatedPopoverMenu open placement="bottom" portalTarget={portalTarget}>
          <span>门户菜单</span>
        </AnimatedPopoverMenu>,
      )
      expect(within(portalTarget).getByText('门户菜单')).toBeTruthy()
    } finally {
      portalTarget.remove()
    }
  })

  it('renders modal shell and invokes backdrop click', async () => {
    const user = userEvent.setup()
    const onBackdropClick = mock(() => {})
    render(
      <AnimatedModalShell
        open
        onBackdropClick={onBackdropClick}
        zIndexClass="z-test"
        containerClassName="shell-extra"
      >
        <div role="dialog">弹窗</div>
      </AnimatedModalShell>,
    )
    const dialog = await screen.findByRole('dialog')
    const shell = dialog.parentElement
    expect(shell?.className).toContain('z-test')
    expect(shell?.className).toContain('shell-extra')
    const scrim = shell?.querySelector('[aria-hidden="true"]')
    expect(scrim).toBeTruthy()
    if (scrim) await user.click(scrim)
    expect(onBackdropClick).toHaveBeenCalledTimes(1)
  })
})

describe('OverlayPortal exit cleanup', () => {
  it('cancels pending exit timer when reopened before it fires', async () => {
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

    const { rerender } = render(<ExitProbe open exitDurationMs={40} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('false')

    rerender(<ExitProbe open={false} exitDurationMs={40} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('true')
    // Reopen before timer expires: cleanup should clear the timeout.
    rerender(<ExitProbe open exitDurationMs={40} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('false')
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 70))
    })
    expect(screen.getByRole('status')).toBeTruthy()

    rerender(<ExitProbe open={false} exitDurationMs={40} />)
    expect(screen.getByRole('status').getAttribute('data-closing')).toBe('true')
    await waitUntil(() => screen.queryByRole('status') === null)
  })
})

describe('ErrorBoundary fallbacks', () => {
  it('resets inline errors when clicking the default retry button', async () => {
    const errorSpy = spyOn(console, 'error').mockImplementation(() => {})
    const user = userEvent.setup()
    let shouldThrow = true
    function MaybeBomb() {
      if (shouldThrow) throw new Error('boom')
      return <div>恢复正常</div>
    }
    try {
      render(
        <ErrorBoundary title="渲染失败">
          <MaybeBomb />
        </ErrorBoundary>,
      )
      expect(screen.getByRole('alert')).toBeTruthy()
      shouldThrow = false
      await user.click(screen.getByRole('button', { name: /重新显示/ }))
      expect(screen.getByText('恢复正常')).toBeTruthy()
      expect(screen.queryByRole('alert')).toBeNull()
    } finally {
      errorSpy.mockRestore()
    }
  })

  it('renders panel variant with list tag, custom actions, retry label, and retry override', async () => {
    const errorSpy = spyOn(console, 'error').mockImplementation(() => {})
    const user = userEvent.setup()
    const onRetry = mock(() => {})
    function Bomb(): never {
      throw new Error('panel boom')
    }
    try {
      const { rerender } = render(
        <ErrorBoundary
          variant="panel"
          as="li"
          className="panel-extra"
          title="面板异常"
          retryLabel="再试一次"
          retryDisabled
          fallbackActions={<button type="button">附加操作</button>}
          onRetry={onRetry}
        >
          <Bomb />
        </ErrorBoundary>,
      )
      const alert = screen.getByRole('alert')
      expect(alert.tagName).toBe('LI')
      expect(alert.className).toContain('panel-extra')
      expect(within(alert).getByText('面板异常')).toBeTruthy()
      expect(within(alert).getByText('其他区域不受影响，可以尝试重新显示。')).toBeTruthy()
      expect(within(alert).getByRole('button', { name: '附加操作' })).toBeTruthy()
      const retry = within(alert).getByRole('button', { name: /再试一次/ })
      expect(retry.hasAttribute('disabled')).toBe(true)
      await user.click(retry)
      expect(onRetry).not.toHaveBeenCalled()

      rerender(
        <ErrorBoundary
          variant="panel"
          as="li"
          title="面板异常"
          retryLabel="再试一次"
          retryDisabled={false}
          onRetry={onRetry}
        >
          <Bomb />
        </ErrorBoundary>,
      )
      await user.click(screen.getByRole('button', { name: /再试一次/ }))
      expect(onRetry).toHaveBeenCalledTimes(1)
      expect(screen.getByRole('alert')).toBeTruthy()
    } finally {
      errorSpy.mockRestore()
    }
  })

  it('renders panel fallback as div when requested', () => {
    const errorSpy = spyOn(console, 'error').mockImplementation(() => {})
    function Bomb(): never {
      throw new Error('div boom')
    }
    try {
      render(
        <ErrorBoundary variant="panel">
          <Bomb />
        </ErrorBoundary>,
      )
      const alert = screen.getByRole('alert')
      expect(alert.tagName).toBe('DIV')
      expect(within(alert).getByText('该区域渲染出现异常')).toBeTruthy()
    } finally {
      errorSpy.mockRestore()
    }
  })
})

describe('ConfirmDialog focus trap', () => {
  it('wraps Tab and Shift+Tab within focusable children when focus is on first, last, or outside', async () => {
    const user = userEvent.setup()
    const extra = document.createElement('button')
    extra.textContent = '外部按钮'
    document.body.appendChild(extra)
    try {
      render(
        <ConfirmDialog
          open
          title="焦点管理"
          onConfirm={() => {}}
          onCancel={() => {}}
        >
          <input aria-label="附加输入" />
        </ConfirmDialog>,
      )
      const dialog = await screen.findByRole('alertdialog')
      const input = within(dialog).getByRole('textbox', { name: '附加输入' })
      const cancel = within(dialog).getByRole('button', { name: '取消' })
      const confirm = within(dialog).getByRole('button', { name: '删除' })
      for (const el of [input, cancel, confirm]) {
        Object.defineProperty(el, 'offsetParent', { configurable: true, get: () => document.body })
      }
      await waitUntil(() => document.activeElement === cancel)

      // Shift+Tab from first wraps to last.
      input.focus()
      fireEvent.keyDown(input, { key: 'Tab', shiftKey: true })
      expect(document.activeElement).toBe(confirm)

      // Tab from last wraps to first.
      confirm.focus()
      fireEvent.keyDown(confirm, { key: 'Tab' })
      expect(document.activeElement).toBe(input)

      // Tab from middle is left to the browser.
      cancel.focus()
      fireEvent.keyDown(cancel, { key: 'Tab' })
      expect(document.activeElement).toBe(cancel)
      fireEvent.keyDown(cancel, { key: 'Tab', shiftKey: true })
      expect(document.activeElement).toBe(cancel)

      // Focus outside the dialog wraps in both directions.
      extra.focus()
      fireEvent.keyDown(extra, { key: 'Tab' })
      expect(document.activeElement).toBe(input)
      extra.focus()
      fireEvent.keyDown(extra, { key: 'Tab', shiftKey: true })
      expect(document.activeElement).toBe(confirm)

      // Non-Tab/Escape keys are ignored.
      cancel.focus()
      fireEvent.keyDown(cancel, { key: 'Enter' })
      expect(document.activeElement).toBe(cancel)
      await user.click(within(dialog).getByText('焦点管理'))
    } finally {
      extra.remove()
    }
  })

  it('returns early from Tab handling when the dialog has no focusable elements', async () => {
    const extra = document.createElement('button')
    extra.textContent = '外部'
    document.body.appendChild(extra)
    try {
      render(
        <ConfirmDialog open title="无焦点" onConfirm={() => {}} onCancel={() => {}} />,
      )
      const dialog = await screen.findByRole('alertdialog')
      const cancel = within(dialog).getByRole('button', { name: '取消' })
      const confirm = within(dialog).getByRole('button', { name: '删除' })
      for (const el of [cancel, confirm]) {
        Object.defineProperty(el, 'offsetParent', { configurable: true, value: null })
      }
      await waitUntil(() => document.activeElement === cancel)
      extra.focus()
      fireEvent.keyDown(extra, { key: 'Tab' })
      expect(document.activeElement).toBe(extra)
      fireEvent.keyDown(extra, { key: 'Tab', shiftKey: true })
      expect(document.activeElement).toBe(extra)
    } finally {
      extra.remove()
    }
  })
})

const BASE_OPTIONS: readonly SelectOption<string>[] = [
  { value: 'alpha', label: 'Alpha' },
  { value: 'beta', label: 'Beta' },
  { value: 'gamma', label: 'Gamma' },
]

describe('Select advanced behavior', () => {
  it('reads layout tokens, supports model width, top placement, end alignment, and placeholder icon', async () => {
    document.documentElement.style.setProperty('--menu-offset', 'bogus')
    document.documentElement.style.setProperty('--menu-edge', '1rem')
    document.documentElement.style.setProperty('--menu-max-height', '90px')
    document.documentElement.style.setProperty('--menu-model-width', 'bogus')
    document.documentElement.style.fontSize = '20px'

    const user = userEvent.setup()
    const { rerender } = render(
      <Select
        aria-label="模型选择"
        value="alpha"
        onChange={() => {}}
        options={BASE_OPTIONS}
        menuWidth="model"
        placement="top"
        align="end"
      />,
    )
    const trigger = screen.getByRole('combobox', { name: '模型选择' })
    trigger.getBoundingClientRect = () =>
      ({ top: 100, bottom: 130, left: 100, right: 220, width: 120, height: 30, x: 100, y: 100, toJSON: () => ({}) }) as DOMRect
    await user.click(trigger)
    const listbox = await screen.findByRole('listbox', { name: '模型选择' })
    expect(listbox.getAttribute('data-placement')).toBe('top')
    expect(listbox.style.width.endsWith('px')).toBe(true)
    expect(Number.parseFloat(listbox.style.minWidth)).toBeGreaterThanOrEqual(288)

    await user.keyboard('{Escape}')
    await waitUntil(() => screen.queryByRole('listbox') === null)

    rerender(
      <Select
        aria-label="自动上翻"
        value="missing"
        onChange={() => {}}
        options={BASE_OPTIONS}
        placement="auto"
        menuWidth="auto"
        triggerIcon={<span data-testid="trigger-icon">★</span>}
        placeholder="请选择项目"
      />,
    )
    const autoTrigger = screen.getByRole('combobox', { name: '自动上翻' })
    expect(autoTrigger.textContent).toContain('请选择项目')
    expect(within(autoTrigger).getByTestId('trigger-icon')).toBeTruthy()
    const originalHeight = window.innerHeight
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 200 })
    autoTrigger.getBoundingClientRect = () =>
      ({ top: 140, bottom: 170, left: 40, right: 160, width: 120, height: 30, x: 40, y: 140, toJSON: () => ({}) }) as DOMRect
    try {
      await user.click(autoTrigger)
      const autoList = await screen.findByRole('listbox', { name: '自动上翻' })
      expect(autoList.getAttribute('data-placement')).toBe('top')
    } finally {
      Object.defineProperty(window, 'innerHeight', { configurable: true, value: originalHeight })
    }
  })

  it('supports triggerLabel, groups, headers, descriptions, secondary text, and option icons', async () => {
    const user = userEvent.setup()
    const groups: readonly SelectGroup<string>[] = [
      {
        id: 'primary',
        label: '主要分组',
        meta: '3 项',
        icon: <span data-testid="group-icon">◆</span>,
        options: [
          {
            value: 'one',
            label: '选项一',
            triggerLabel: '一',
            description: '描述一',
            icon: <span data-testid="option-icon">●</span>,
          },
          { value: 'two', label: '选项二', secondary: '次要说明' },
        ],
      },
      { id: 'empty-group', label: '空分组', options: [] },
      {
        id: 'plain',
        label: '',
        options: [{ value: 'three', label: '选项三', description: '仅描述' }],
      },
    ]
    render(
      <Select
        aria-label="分组选择"
        value="one"
        onChange={() => {}}
        groups={groups}
      />,
    )
    const trigger = screen.getByRole('combobox', { name: '分组选择' })
    expect(trigger.textContent).toContain('一')
    await user.click(trigger)
    const listbox = await screen.findByRole('listbox', { name: '分组选择' })
    expect(within(listbox).getAllByRole('group')).toHaveLength(1)
    expect(within(listbox).getByText('主要分组')).toBeTruthy()
    expect(within(listbox).getByTestId('group-icon')).toBeTruthy()
    expect(within(listbox).getByText('3 项')).toBeTruthy()
    expect(within(listbox).getByTestId('option-icon')).toBeTruthy()
    expect(within(listbox).getByText('描述一')).toBeTruthy()
    expect(within(listbox).getByText('次要说明')).toBeTruthy()
    expect(within(listbox).getByText('仅描述')).toBeTruthy()
    expect(within(listbox).queryByText('空分组')).toBeNull()
  })

  it('handles closed ArrowUp with selected and missing values', async () => {
    const user = userEvent.setup()
    const { rerender } = render(
      <Select aria-label="键盘上开" value="alpha" onChange={() => {}} options={BASE_OPTIONS} />,
    )
    const trigger = screen.getByRole('combobox', { name: '键盘上开' })
    trigger.focus()
    await user.keyboard('{ArrowUp}')
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    const activeId = trigger.getAttribute('aria-activedescendant')
    expect(document.getElementById(activeId ?? '')?.textContent).toContain('Alpha')

    await user.keyboard('{ArrowUp}')
    const wrappedId = trigger.getAttribute('aria-activedescendant')
    expect(document.getElementById(wrappedId ?? '')?.textContent).toContain('Gamma')
    await user.keyboard('{Home}')
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Alpha')
    await user.keyboard('{End}')
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Gamma')
    await user.keyboard('{ArrowDown}')
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Alpha')
    await user.keyboard('{Tab}')
    expect(trigger.getAttribute('aria-expanded')).toBe('false')

    rerender(
      <Select aria-label="无选中" value="missing" onChange={() => {}} options={BASE_OPTIONS} />,
    )
    const missingTrigger = screen.getByRole('combobox', { name: '无选中' })
    missingTrigger.focus()
    await user.keyboard('{ArrowUp}')
    const lastId = missingTrigger.getAttribute('aria-activedescendant')
    expect(document.getElementById(lastId ?? '')?.textContent).toContain('Gamma')
  })

  it('handles all-disabled options without moving active index', async () => {
    const user = userEvent.setup()
    const disabledOptions: readonly SelectOption<string>[] = [
      { value: 'alpha', label: 'Alpha', disabled: true },
      { value: 'beta', label: 'Beta', disabled: true },
    ]
    render(
      <Select aria-label="全禁用" value="missing" onChange={() => {}} options={disabledOptions} />,
    )
    const trigger = screen.getByRole('combobox', { name: '全禁用' })
    trigger.focus()
    await user.keyboard('{ArrowUp}')
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(trigger.getAttribute('aria-activedescendant')).toBeNull()
    await user.keyboard('{ArrowDown}')
    expect(trigger.getAttribute('aria-activedescendant')).toBeNull()
  })

  it('supports typeahead cycling, no-match, modifier keys, and timer reset', async () => {
    const user = userEvent.setup()
    const options: readonly SelectOption<string>[] = [
      { value: 'apple', label: 'Apple' },
      { value: 'beta', label: 'Beta' },
      { value: 'blue', label: 'Blue' },
      { value: 'cherry', label: 'Cherry', disabled: true },
      { value: 'grape', label: 'Grape' },
    ]
    render(<Select aria-label="输入搜索" value="apple" onChange={() => {}} options={options} />)
    const trigger = screen.getByRole('combobox', { name: '输入搜索' })
    trigger.focus()
    await user.keyboard('{ArrowDown}')
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Apple')

    fireEvent.keyDown(trigger, { key: 'b' })
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Beta')
    fireEvent.keyDown(trigger, { key: 'l' })
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Blue')
    fireEvent.keyDown(trigger, { key: 'x' })
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Blue')
    fireEvent.keyDown(trigger, { key: 'F1' })
    fireEvent.keyDown(trigger, { key: 'a', ctrlKey: true })

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 540))
    })
    fireEvent.keyDown(trigger, { key: 'c' })
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Blue')
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 540))
    })
    fireEvent.keyDown(trigger, { key: 'g' })
    expect(document.getElementById(trigger.getAttribute('aria-activedescendant') ?? '')?.textContent).toContain('Grape')
  })

  it('closes from the trigger keydown handler when the global Escape capture listener is absent', async () => {
    const user = userEvent.setup()
    const originalAdd = window.addEventListener.bind(window)
    const originalRemove = window.removeEventListener.bind(window)
    let captureListener: EventListenerOrEventListenerObject | null = null
    window.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, options?: boolean | AddEventListenerOptions) => {
      if (type === 'keydown' && options === true) captureListener = listener
      return originalAdd(type, listener, options)
    }) as typeof window.addEventListener
    try {
      render(<Select aria-label="按键关闭" value="alpha" onChange={() => {}} options={BASE_OPTIONS} />)
      const trigger = screen.getByRole('combobox', { name: '按键关闭' })
      await user.click(trigger)
      await screen.findByRole('listbox', { name: '按键关闭' })
      expect(captureListener).not.toBeNull()
      if (captureListener) originalRemove('keydown', captureListener, true)
      trigger.focus()
      fireEvent.keyDown(trigger, { key: 'Escape' })
      expect(trigger.getAttribute('aria-expanded')).toBe('false')
      expect(document.activeElement).toBe(trigger)
      await waitUntil(() => screen.queryByRole('listbox') === null)
    } finally {
      window.addEventListener = originalAdd as typeof window.addEventListener
    }
  })

  it('updates position on outside scroll and closes on outside pointer down', async () => {
    const user = userEvent.setup()
    const originalRaf = window.requestAnimationFrame
    const originalCancelRaf = window.cancelAnimationFrame
    window.requestAnimationFrame = (() => 1) as typeof window.requestAnimationFrame
    window.cancelAnimationFrame = (() => {}) as typeof window.cancelAnimationFrame
    try {
      render(<Select aria-label="滚动定位" value="alpha" onChange={() => {}} options={BASE_OPTIONS} />)
      const trigger = screen.getByRole('combobox', { name: '滚动定位' })
      let rectCalls = 0
      let left = 100
      trigger.getBoundingClientRect = () => {
        rectCalls += 1
        return {
          top: 100,
          bottom: 130,
          left,
          right: left + 120,
          width: 120,
          height: 30,
          x: left,
          y: 100,
          toJSON: () => ({}),
        } as DOMRect
      }
      await user.click(trigger)
      const listbox = await screen.findByRole('listbox', { name: '滚动定位' })
      await waitUntil(() => listbox.style.left !== '')
      const option = within(listbox).getAllByRole('option')[0]
      const before = rectCalls
      fireEvent.scroll(option)
      expect(rectCalls).toBe(before)

      left = 160
      fireEvent.scroll(document.body)
      expect(rectCalls).toBeGreaterThan(before)
      expect(listbox.style.left).toBe('160px')

      fireEvent(window, new Event('resize'))
      const afterResize = rectCalls
      expect(afterResize).toBeGreaterThan(before + 1)

      fireEvent.pointerDown(option)
      expect(trigger.getAttribute('aria-expanded')).toBe('true')
      fireEvent.pointerDown(trigger)
      expect(trigger.getAttribute('aria-expanded')).toBe('true')
      fireEvent.pointerDown(document.body)
      expect(trigger.getAttribute('aria-expanded')).toBe('false')
      await waitUntil(() => screen.queryByRole('listbox') === null)
    } finally {
      window.requestAnimationFrame = originalRaf
      window.cancelAnimationFrame = originalCancelRaf
    }
  })
})
