import { CaretDownIcon, CheckIcon } from '@/components/icons/muse'
import { type ReactNode, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { AnimatePresence, motion } from 'motion/react'
import { cn } from '@/lib/cn'
import { menuPanelVariants } from '@/lib/motion'
import { useOverlayContainer } from './overlay-portal'
import {
  FLOATING_MENU_PANEL,
  MENU_OPTION_BASE,
  MENU_OPTION_FOCUSED,
  MENU_OPTION_IDLE,
  MENU_OPTION_SELECTED,
  SELECT_TRIGGER_COMPACT,
  SELECT_TRIGGER_FIELD,
  SELECT_TRIGGER_GHOST,
} from './selection-classes'
import { iconSize } from './size'

export interface SelectOption<T extends string = string> {
  value: T
  label: string
  /** Optional text used for selected trigger display when shorter than label. */
  triggerLabel?: string
  description?: string
  secondary?: string
  icon?: ReactNode
  disabled?: boolean
}

export interface SelectGroup<T extends string = string> {
  id: string
  label: ReactNode
  meta?: ReactNode
  icon?: ReactNode
  options: readonly SelectOption<T>[]
}

export interface SelectProps<T extends string = string> {
  id?: string
  value: T
  onChange: (value: T) => void
  options?: readonly SelectOption<T>[]
  groups?: readonly SelectGroup<T>[]
  placeholder?: string
  emptyLabel?: string
  disabled?: boolean
  variant?: 'field' | 'compact' | 'ghost'
  placement?: 'auto' | 'top' | 'bottom'
  menuWidth?: 'trigger' | 'model' | 'auto'
  align?: 'start' | 'end'
  triggerIcon?: ReactNode
  className?: string
  menuClassName?: string
  'aria-label'?: string
  'aria-describedby'?: string
}

interface MenuCoords {
  top: number
  left: number
  minWidth: number
  width?: number
  maxWidth: number
  maxHeight: number
  placedTop: boolean
}

const FALLBACK_OFFSET_PX = 4
const FALLBACK_EDGE_PX = 8
const FALLBACK_MAX_HEIGHT_PX = 320
const FALLBACK_MODEL_WIDTH_PX = 288

function readPxToken(name: string, fallback: number): number {
  if (typeof window === 'undefined') return fallback
  const raw = getComputedStyle(document.documentElement).getPropertyValue(name).trim()
  if (!raw) return fallback
  const n = Number.parseFloat(raw)
  if (Number.isNaN(n)) return fallback
  if (raw.endsWith('rem')) {
    const rootSize = Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 16
    return n * rootSize
  }
  return n
}

export function Select<T extends string = string>({
  id,
  value,
  onChange,
  options,
  groups,
  placeholder = '请选择',
  emptyLabel = '暂无可选项',
  disabled = false,
  variant = 'field',
  placement = 'auto',
  menuWidth = 'trigger',
  align = 'start',
  triggerIcon,
  className,
  menuClassName,
  'aria-label': ariaLabel,
  'aria-describedby': ariaDescribedBy,
}: SelectProps<T>) {
  const reactId = useId()
  const triggerId = id ?? `${reactId}-trigger`
  const listboxId = `${reactId}-listbox`
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)
  const optionRefs = useRef<Map<number, HTMLButtonElement>>(new Map())
  const typeaheadRef = useRef<{ buffer: string; timer: number | null }>({ buffer: '', timer: null })

  const [open, setOpen] = useState(false)
  const [activeIndex, setActiveIndex] = useState(-1)
  const [coords, setCoords] = useState<MenuCoords | null>(null)

  const container = useOverlayContainer()

  const normalizedGroups: readonly SelectGroup<T>[] = useMemo(() => {
    if (groups) return groups
    return [{ id: '__flat__', label: '', options: options ?? [] }]
  }, [groups, options])

  const flatOptions = useMemo(() => {
    const list: SelectOption<T>[] = []
    for (const group of normalizedGroups) {
      for (const opt of group.options) {
        list.push(opt)
      }
    }
    return list
  }, [normalizedGroups])

  const selectedIndex = useMemo(() => flatOptions.findIndex((o) => o.value === value), [flatOptions, value])
  const selectedOption = selectedIndex >= 0 ? flatOptions[selectedIndex] : undefined

  const findEnabledIndex = useCallback(
    (start: number, delta: 1 | -1): number => {
      if (flatOptions.length === 0) return -1
      let idx = start
      for (let i = 0; i < flatOptions.length; i++) {
        idx = (idx + delta + flatOptions.length) % flatOptions.length
        if (!flatOptions[idx]?.disabled) return idx
      }
      return -1
    },
    [flatOptions],
  )

  const findFirstEnabled = useCallback(() => flatOptions.findIndex((o) => !o.disabled), [flatOptions])
  const findLastEnabled = useCallback(() => {
    for (let i = flatOptions.length - 1; i >= 0; i--) {
      if (!flatOptions[i]?.disabled) return i
    }
    return -1
  }, [flatOptions])

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current
    if (!trigger) return

    const rect = trigger.getBoundingClientRect()
    const offset = readPxToken('--menu-offset', FALLBACK_OFFSET_PX)
    const edge = readPxToken('--menu-edge', FALLBACK_EDGE_PX)
    const maxCap = readPxToken('--menu-max-height', FALLBACK_MAX_HEIGHT_PX)
    const modelWidth = readPxToken('--menu-model-width', FALLBACK_MODEL_WIDTH_PX)

    const viewportW = window.innerWidth
    const viewportH = window.innerHeight
    const maxViewportW = Math.max(160, viewportW - edge * 2)

    const spaceBelow = viewportH - rect.bottom - offset - edge
    const spaceAbove = rect.top - offset - edge
    const preferTop = placement === 'top' || (placement === 'auto' && spaceBelow < 180 && spaceAbove > spaceBelow)

    const availableH = Math.max(120, Math.min(maxCap, preferTop ? spaceAbove : spaceBelow))
    const renderedH = menuRef.current?.offsetHeight ?? Math.min(availableH, Math.max(44, flatOptions.length * 36 + 12))
    const usedH = Math.min(renderedH, availableH)

    const top = preferTop ? Math.max(edge, rect.top - offset - usedH) : Math.min(viewportH - edge - usedH, rect.bottom + offset)

    let targetMinWidth = rect.width
    let targetWidth: number | undefined
    let targetMaxWidth = Math.min(maxViewportW, Math.max(rect.width, 320))
    if (menuWidth === 'trigger') {
      targetMinWidth = rect.width
      targetWidth = undefined
      targetMaxWidth = Math.min(maxViewportW, Math.max(rect.width, 320))
    } else if (menuWidth === 'model') {
      targetMinWidth = Math.max(rect.width, modelWidth)
      targetWidth = Math.min(maxViewportW, Math.max(rect.width, modelWidth))
      targetMaxWidth = targetWidth
    } else {
      targetMinWidth = Math.max(rect.width, 160)
      targetMaxWidth = Math.min(maxViewportW, Math.max(rect.width, 360))
    }

    const measuredW = menuRef.current ? Math.max(menuRef.current.offsetWidth, menuRef.current.scrollWidth) : targetMinWidth
    const estWidth = targetWidth ?? Math.min(targetMaxWidth, Math.max(targetMinWidth, measuredW))
    let left = align === 'end' ? rect.right - estWidth : rect.left
    left = Math.max(edge, Math.min(left, viewportW - edge - estWidth))

    setCoords({
      top,
      left,
      minWidth: targetMinWidth,
      width: targetWidth,
      maxWidth: targetMaxWidth,
      maxHeight: availableH,
      placedTop: preferTop,
    })
  }, [align, flatOptions.length, menuWidth, placement])

  const closeMenu = useCallback((returnFocus: boolean) => {
    setOpen(false)
    if (returnFocus) {
      triggerRef.current?.focus()
    }
  }, [])

  const openMenu = useCallback(
    (initialFocus?: 'selected' | 'first' | 'last') => {
      if (disabled) return
      let next = -1
      if (initialFocus === 'first') next = findFirstEnabled()
      else if (initialFocus === 'last') next = findLastEnabled()
      else if (selectedIndex >= 0 && !flatOptions[selectedIndex]?.disabled) next = selectedIndex
      else next = findFirstEnabled()

      setActiveIndex(next)
      setOpen(true)
    },
    [disabled, findFirstEnabled, findLastEnabled, flatOptions, selectedIndex],
  )

  const commitOption = useCallback(
    (idx: number) => {
      const opt = flatOptions[idx]
      if (!opt || opt.disabled) return
      onChange(opt.value)
      closeMenu(true)
    },
    [closeMenu, flatOptions, onChange],
  )

  // Position immediately on open and keep synced on scroll/resize
  useLayoutEffect(() => {
    if (!open) return
    updatePosition()
    const raf = window.requestAnimationFrame(updatePosition)
    const onResize = () => updatePosition()
    const onScroll = (e: Event) => {
      if (menuRef.current && e.target instanceof Node && menuRef.current.contains(e.target)) return
      updatePosition()
    }
    window.addEventListener('resize', onResize)
    window.addEventListener('scroll', onScroll, true)
    return () => {
      window.cancelAnimationFrame(raf)
      window.removeEventListener('resize', onResize)
      window.removeEventListener('scroll', onScroll, true)
    }
  }, [open, updatePosition])

  // Scroll active/selected item into view when opened or navigated
  useEffect(() => {
    if (!open || activeIndex < 0) return
    optionRefs.current.get(activeIndex)?.scrollIntoView({ block: 'nearest' })
  }, [open, activeIndex])

  // Outside pointerdown closes without stealing focus from target element
  useEffect(() => {
    if (!open) return
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null
      if (!target) return
      if (triggerRef.current?.contains(target)) return
      if (menuRef.current?.contains(target)) return
      closeMenu(false)
    }
    const onKeyCapture = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        closeMenu(true)
      }
    }
    window.addEventListener('pointerdown', onPointerDown, true)
    window.addEventListener('keydown', onKeyCapture, true)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown, true)
      window.removeEventListener('keydown', onKeyCapture, true)
    }
  }, [closeMenu, open])

  // Clear pending typeahead timer on unmount
  useEffect(() => {
    const state = typeaheadRef.current
    return () => {
      if (state.timer !== null) window.clearTimeout(state.timer)
    }
  }, [])

  const handleTypeahead = (key: string) => {
    if (key.length !== 1 || !/\S/.test(key)) return false
    const state = typeaheadRef.current
    state.buffer += key.toLowerCase()
    if (state.timer !== null) window.clearTimeout(state.timer)
    state.timer = window.setTimeout(() => {
      state.buffer = ''
      state.timer = null
    }, 500)

    const start = activeIndex >= 0 ? activeIndex : -1
    for (let offset = 1; offset <= flatOptions.length; offset++) {
      const idx = (start + offset) % flatOptions.length
      const opt = flatOptions[idx]
      if (opt && !opt.disabled && opt.label.toLowerCase().startsWith(state.buffer)) {
        setActiveIndex(idx)
        return true
      }
    }
    return false
  }

  const handleTriggerKeyDown = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (disabled) return

    if (!open) {
      if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown') {
        e.preventDefault()
        openMenu(e.key === 'ArrowDown' ? (selectedIndex >= 0 ? 'selected' : 'first') : 'selected')
      } else if (e.key === 'ArrowUp') {
        e.preventDefault()
        openMenu(selectedIndex >= 0 ? 'selected' : 'last')
      }
      return
    }

    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault()
        setActiveIndex((prev) => findEnabledIndex(prev < 0 ? -1 : prev, 1))
        break
      case 'ArrowUp':
        e.preventDefault()
        setActiveIndex((prev) => findEnabledIndex(prev < 0 ? flatOptions.length : prev, -1))
        break
      case 'Home':
        e.preventDefault()
        setActiveIndex(findFirstEnabled())
        break
      case 'End':
        e.preventDefault()
        setActiveIndex(findLastEnabled())
        break
      case 'Enter':
      case ' ':
        e.preventDefault()
        if (activeIndex >= 0) commitOption(activeIndex)
        break
      case 'Tab':
        closeMenu(false)
        break
      case 'Escape':
        e.preventDefault()
        e.stopPropagation()
        closeMenu(true)
        break
      default:
        if (!e.ctrlKey && !e.metaKey && !e.altKey) {
          handleTypeahead(e.key)
        }
        break
    }
  }

  const triggerClass =
    variant === 'ghost' ? SELECT_TRIGGER_GHOST : variant === 'compact' ? SELECT_TRIGGER_COMPACT : SELECT_TRIGGER_FIELD

  const activeOptionId = open && activeIndex >= 0 ? `${reactId}-opt-${activeIndex}` : undefined

  const triggerContent = selectedOption ? (
    <span className="flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden">
      {(triggerIcon ?? selectedOption.icon) && (
        <span className="inline-flex shrink-0 items-center justify-center">
          {triggerIcon ?? selectedOption.icon}
        </span>
      )}
      <span className="select-trigger-label min-w-0 flex-1 truncate">{selectedOption.triggerLabel ?? selectedOption.label}</span>
    </span>
  ) : (
    <span className="flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden text-muted-foreground">
      {triggerIcon && (
        <span className="inline-flex shrink-0 items-center justify-center">
          {triggerIcon}
        </span>
      )}
      <span className="select-trigger-label min-w-0 flex-1 truncate">{placeholder}</span>
    </span>
  )

  let globalIndex = -1

  return (
    <>
      <button
        ref={triggerRef}
        id={triggerId}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-activedescendant={activeOptionId}
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
        disabled={disabled}
        onClick={() => {
          if (open) closeMenu(false)
          else openMenu('selected')
        }}
        onKeyDown={handleTriggerKeyDown}
        className={cn(triggerClass, disabled && 'is-disabled', className)}
      >
        {triggerContent}
        <CaretDownIcon
          className={cn(variant === 'field' ? iconSize.sm : iconSize.xs, 'shrink-0 text-muted-foreground transition-transform', open && 'rotate-180')}
          aria-hidden="true"
        />
      </button>

      {open && container && typeof document !== 'undefined' && createPortal(
        <AnimatePresence>
          {open && (
            <motion.div
              key="select-listbox"
              ref={menuRef}
              id={listboxId}
              role="listbox"
              aria-label={ariaLabel}
              tabIndex={-1}
              data-placement={coords?.placedTop ? 'top' : 'bottom'}
              variants={menuPanelVariants(coords?.placedTop ? 'top' : 'bottom')}
              initial="initial"
              animate="animate"
              exit="exit"
              style={{
                position: 'fixed',
                top: coords ? `${coords.top}px` : undefined,
                left: coords ? `${coords.left}px` : undefined,
                minWidth: coords ? `${coords.minWidth}px` : undefined,
                width: coords?.width ? `${coords.width}px` : undefined,
                maxWidth: coords ? `${coords.maxWidth}px` : undefined,
                maxHeight: coords ? `${coords.maxHeight}px` : undefined,
                visibility: coords ? 'visible' : 'hidden',
              }}
              className={cn(
                FLOATING_MENU_PANEL,
                'z-dropdown overflow-y-auto',
                menuClassName,
              )}
            >
            {flatOptions.length === 0 ? (
              <div className="px-2.5 py-2 text-xs text-muted-foreground">{emptyLabel}</div>
            ) : (
              normalizedGroups.map((group) => {
                if (group.options.length === 0) return null
                const showHeader = group.id !== '__flat__' && Boolean(group.label)
                return (
                  <div key={group.id} role={showHeader ? 'group' : undefined} className="not-first:mt-1">
                    {showHeader && (
                      <div className="flex items-center justify-between gap-2 px-2.5 py-1 text-overline text-muted-foreground">
                        <span className="flex min-w-0 items-center gap-1.5">
                          {group.icon}
                          <span className="truncate">{group.label}</span>
                        </span>
                        {group.meta && <span className="shrink-0 font-normal">{group.meta}</span>}
                      </div>
                    )}
                    {group.options.map((opt) => {
                      globalIndex += 1
                      const idx = globalIndex
                      const isSelected = opt.value === value
                      const isFocused = open && idx === activeIndex
                      return (
                        <button
                          key={`${group.id}-${opt.value}-${idx}`}
                          ref={(el) => {
                            if (el) optionRefs.current.set(idx, el)
                            else optionRefs.current.delete(idx)
                          }}
                          id={`${reactId}-opt-${idx}`}
                          type="button"
                          role="option"
                          tabIndex={-1}
                          aria-selected={isSelected}
                          aria-disabled={opt.disabled || undefined}
                          disabled={opt.disabled}
                          onMouseDown={(e) => {
                            // Keep focus on trigger so aria-activedescendant & return focus stay predictable
                            e.preventDefault()
                          }}
                          onMouseEnter={() => {
                            if (!opt.disabled) setActiveIndex(idx)
                          }}
                          onClick={() => commitOption(idx)}
                          className={cn(
                            MENU_OPTION_BASE,
                            isSelected ? MENU_OPTION_SELECTED : MENU_OPTION_IDLE,
                            isFocused && MENU_OPTION_FOCUSED,
                            opt.disabled && 'is-disabled',
                          )}
                        >
                          {opt.icon && <span className="flex shrink-0 items-center justify-center">{opt.icon}</span>}
                          <span className="min-w-0 flex-1">
                            <span className="block truncate">{opt.label}</span>
                            {(opt.description || opt.secondary) && (
                              <span className="block truncate text-xs font-normal text-muted-foreground">
                                {opt.description ?? opt.secondary}
                              </span>
                            )}
                          </span>
                          <span className="flex shrink-0 items-center justify-center" aria-hidden="true">
                            {isSelected ? <CheckIcon className={cn(iconSize.sm, 'text-foreground')} /> : <span className="inline-block w-4" />}
                          </span>
                        </button>
                      )
                    })}
                  </div>
                )
              })
            )}
            </motion.div>
          )}
        </AnimatePresence>,
        container,
      )}
    </>
  )
}
