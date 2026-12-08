import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import * as React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { Alert } from './alert.tsx'
import { Avatar } from './avatar.tsx'
import { Badge } from './badge.tsx'
import { Button } from './button.tsx'
import { Card, CardBody, CardDescription, CardFooter, CardHeader, CardTitle } from './card.tsx'
import { Checkbox } from './checkbox.tsx'
import { Divider } from './divider.tsx'
import { EmptyState } from './empty-state.tsx'
import { Field, FieldGroup } from './field.tsx'
import { Input } from './input.tsx'
import { PageHeader } from './page-header.tsx'
import { Progress } from './progress.tsx'
import { SectionHeader } from './section-header.tsx'
import { SegmentedControl } from './segmented-control.tsx'
import { Select } from './select.tsx'
import { Skeleton, SkeletonRow, SkeletonText, SkeletonTile } from './skeleton.tsx'
import { Spinner } from './spinner.tsx'
import { Switch } from './switch.tsx'
import { Table, TableBody, TableCell, TableFrame, TableHeadCell, TableHeader, TableRow, TableSkeletonRow, TableStateRow } from './table.tsx'
import { Tabs } from './tabs.tsx'
import { Textarea } from './textarea.tsx'

// tsx executes Next's jsx:preserve sources with the classic JSX transform.
const originalReact = Object.getOwnPropertyDescriptor(globalThis, 'React')
before(() => Object.defineProperty(globalThis, 'React', { configurable: true, value: React }))
after(() => {
  if (originalReact) Object.defineProperty(globalThis, 'React', originalReact)
  else delete globalThis.React
})
const h = React.createElement
const html = (type, props, ...children) => renderToStaticMarkup(h(type, props, ...children))
const noChange = () => {}

test('fields associate labels, both feedback nodes and required state for all native controls', () => {
  const controls = [
    [Input, { defaultValue: 'demo' }, /<input\b/],
    [Textarea, { defaultValue: 'notes', disabled: true }, /<textarea\b[^>]*rows="3"/],
    [Select, { defaultValue: 'b', width: 'content', children: [h('option', { key: 'a', value: 'a' }, 'A'), h('option', { key: 'b', value: 'b' }, 'B')] }, /<select\b/],
  ]
  for (const [Control, props, tag] of controls) {
    const invalid = html(FieldGroup, null, h(Field, { id: 'details', label: 'Details', required: true, hint: 'Example hint', error: 'Correct details', keepHintOnError: true }, h(Control, props)))
    assert.match(invalid, tag)
    assert.match(invalid, /<label[^>]+for="details"/)
    assert.match(invalid, /id="details"[^>]*aria-invalid="true"[^>]*aria-describedby="details-error details-hint"[^>]*aria-required="true"/)
    assert.match(invalid, /id="details-error"[^>]*>.*?<span>Correct details<\/span>/s)
    assert.match(invalid, /id="details-hint"[^>]*>Example hint/)
    const ordinary = html(Field, { label: 'Details', hint: 'Read me' }, h(Control, props))
    const [, id] = ordinary.match(/<label[^>]+for="([^"]+)"/)
    const controlTag = [...ordinary.matchAll(/<(?:input|textarea|select)\b[^>]+>/g)][0][0]
    assert.ok(controlTag.includes(`id="${id}"`))
    assert.ok(controlTag.includes(`aria-describedby="${id}-hint"`))
    assert.doesNotMatch(ordinary, /aria-invalid=/)
    const replacement = html(Field, { id: 'feedback', label: 'Details', hint: 'Obsolete hint', error: 'Invalid input' }, h(Control, props))
    assert.doesNotMatch(replacement, /Obsolete hint|feedback-hint/)
  }
  assert.match(html(Input, { id: 'independent', invalid: true }), /id="independent" aria-invalid="true"/)
  assert.match(html(Select, { defaultValue: 'b' }, h('option', { value: 'b' }, 'Choice')), /<option value="b" selected="">Choice/)
})

test('data tables expose a caption, sorting, busy rows and correctly aligned state placeholders', () => {
  const result = html(Table, { caption: 'Pipeline tasks', columns: 2 },
    h(TableHeader, null, h(TableHeadCell, { sort: 'ascending' }, 'Task'), h(TableHeadCell, { align: 'right' }, 'Items')),
    h(TableBody, { busy: true },
      h(TableRow, { hover: true }, h(TableCell, { tone: 'strong' }, 'Export'), h(TableCell, { mono: true, tabular: true, align: 'right' }, '42')),
      h(TableSkeletonRow, { cells: [h(Skeleton, { key: 'skeleton' }), { align: 'right', content: 'Wait' }] }),
      h(TableStateRow, null, 'Fetching pipeline'),
    ),
  )
  assert.match(result, /<caption[^>]*>Pipeline tasks<\/caption>/)
  assert.match(result, /<th scope="col" aria-sort="ascending"[^>]*>Task<\/th>/)
  assert.match(result, /<tbody[^>]*aria-busy="true"/)
  assert.match(result, /<td[^>]+text-right[^>]+tabular-nums[^>]*>42<\/td>/)
  assert.match(result, /<td[^>]+text-right[^>]*>Wait<\/td>/)
  assert.match(result, /<td colSpan="2">Fetching pipeline<\/td>/i)
  const dense = html(TableFrame, { caption: 'Dense results', density: 'dense' }, h(TableBody, null, h(TableStateRow, { colSpan: 4 }, 'None')))
  assert.match(dense, /<table class="w-full text-left text-xs"/)
  assert.match(dense, /<td colSpan="4">None<\/td>/i)
  assert.throws(() => html(TableStateRow, null, 'invalid'), /needs either its own/)
})

test('progress never invents a number while waiting and announces exact units when known', () => {
  const waiting = html(Progress, { value: Number.NaN, variant: 'overlay', label: 'Uploading' })
  assert.match(waiting, /role="progressbar" aria-label="Uploading"/)
  assert.match(waiting, /motion-progress-indeterminate/)
  assert.doesNotMatch(waiting, /aria-valuenow=|aria-valuetext=|\d+%/)
  const running = html(Progress, { min: 1, max: 9, value: 3, label: 'Tasks', valueLabel: '2 of 8', size: 'md' })
  assert.match(running, /aria-valuemin="1" aria-valuemax="9" aria-valuenow="3" aria-valuetext="2 of 8"/)
  assert.match(running, /width:25%/)
  assert.match(html(Progress, { value: 120, showLabelRow: false }), /bg-success[^"]*" style="width:100%"/)
  assert.match(html(Progress, { value: -1 }), /width:0%/)
})

test('switches, checkboxes and tabs preserve native and roving accessibility state', () => {
  const checked = html(Switch, { checked: true, disabled: true, 'aria-label': 'Automatic', onCheckedChange: noChange })
  assert.match(checked, /role="switch" aria-checked="true" aria-label="Automatic" disabled=""/)
  assert.match(html(Switch, { checked: false, 'aria-labelledby': 'auto-label', onCheckedChange: noChange }), /aria-checked="false" aria-labelledby="auto-label"/)
  const checkbox = html(Checkbox, { checked: true, label: 'Keep draft', id: 'keep', name: 'draft', value: 'keep', onCheckedChange: noChange })
  assert.match(checkbox, /<label for="keep"/)
  assert.match(checkbox, /<input(?=[^>]+type="checkbox")(?=[^>]+id="keep")(?=[^>]+checked="")[^>]*>/)
  assert.match(checkbox, /Keep draft/)
  assert.match(html(Checkbox, { checked: false, disabled: true, indeterminate: true, 'aria-label': 'Select all', onCheckedChange: noChange }), /<input(?=[^>]+aria-label="Select all")(?=[^>]+disabled="")[^>]*>/)
  const items = [{ value: 'old', label: 'Old', disabled: true }, { value: 'new', label: 'New' }]
  const segmented = html(SegmentedControl, { items, value: 'old', label: 'Sort', onChange: noChange })
  assert.match(segmented, /role="radiogroup" aria-label="Sort"/)
  assert.match(segmented, /role="radio"[^>]*aria-checked="false"[^>]*tabindex="-1"/i)
  assert.match(segmented, /role="radio"[^>]*aria-checked="false"[^>]*tabindex="0"/i)
  const tabs = html(Tabs, { tabs: [{ id: 'drafts', label: 'Drafts' }, { id: 'published', label: 'Published' }], value: 'published', onChange: noChange })
  assert.match(tabs, /role="tablist"/)
  assert.match(tabs, /role="tab"[^>]*aria-selected="true"[^>]*>.*?Published/s)
  assert.match(tabs, /role="tab"[^>]*aria-selected="false"[^>]*>.*?Drafts/s)
})

test('appearance helpers keep status textual, loading decoration hidden and content in its document outline', () => {
  const urgent = html(Alert, { tone: 'danger', role: 'alert', title: 'Save failed', onDismiss: noChange, icon: false, action: h(Button, null, 'Retry') }, 'No changes lost')
  assert.match(urgent, /role="alert"/)
  assert.match(urgent, /Save failed/)
  assert.match(urgent, /No changes lost/)
  assert.match(urgent, /<button[^>]*aria-label="关闭提示"/)
  assert.match(urgent, /Retry/)
  assert.match(html(Alert, { title: 'Saved' }), /role="status"/)
  const badge = html(Badge, { tone: 'success', variant: 'outline', dot: true, icon: 'Glyph' }, 'Online')
  assert.equal((badge.match(/aria-hidden="true"/g) ?? []).length, 2)
  assert.match(badge, /Online/)
  assert.match(html(Avatar, { initial: ' Alice', status: { tone: 'success', label: 'Online' } }), />A<\/span>.*class="sr-only">Online/s)
  assert.match(html(Avatar, { src: '/avatar.png', alt: 'Profile photo' }), /<img(?=[^>]+alt="Profile photo")(?=[^>]+src="\/avatar.png")[^>]*>/)
  assert.match(html(Avatar, { decorative: true }), /^<span aria-hidden="true"/)
  assert.match(html(Spinner, { label: 'Loading tasks' }), /class="sr-only">Loading tasks/)
  assert.equal((html(SkeletonText, { lines: 3 }).match(/motion-shimmer/g) ?? []).length, 3)
  assert.equal((html(SkeletonRow, { cells: 0, cellWidth: '75px' }).match(/motion-shimmer/g) ?? []).length, 1)
  assert.match(html(SkeletonTile), /aria-hidden="true"/)
  assert.match(html(Divider, { orientation: 'vertical' }), /<hr aria-orientation="vertical"/)
  assert.match(html(Divider, { label: 'or' }), />or<\/span>/)
  assert.match(html(Divider), /^<hr/)
  assert.match(html(EmptyState, { title: 'No files', description: 'Try adding one', actionLabel: 'Add', onAction: noChange }, 'Only you can see them'), /No files.*Try adding one.*<button.*Add.*Only you can see them/s)
  assert.match(html(EmptyState, { title: 'Nothing', action: h('a', { href: '/library' }, 'Library') }), /<a href="\/library">Library<\/a>/)
  assert.match(html(PageHeader, { title: 'Settings', description: 'App settings', meta: 'Your workspace', actions: h('button', null, 'Update') }), /Your workspace.*<h1[^>]*>Settings<\/h1>.*App settings.*Update/s)
  assert.match(html(SectionHeader, { id: 'storage', title: 'Storage', level: 3 }), /<h3 id="storage"[^>]*>Storage<\/h3>/)
  assert.match(html(SectionHeader, { id: 'runtime', title: 'Runtime' }), /<h2 id="runtime"[^>]*>Runtime<\/h2>/)
  const card = html(Card, { density: 'compact' },
    h(CardHeader, null, h(CardTitle, { level: 2 }, 'Summary'), h(CardDescription, null, 'Details')),
    h(CardBody, null, h(CardTitle, null, 'This week'), h(CardTitle, { level: 4 }, 'Totals')),
    h(CardFooter, null, 'Updated'),
  )
  assert.match(card, /<h2[^>]*>Summary<\/h2>.*<p[^>]*>Details<\/p>.*<h3[^>]*>This week<\/h3>.*<h4[^>]*>Totals<\/h4>.*Updated/s)
})
