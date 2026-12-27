import { expect, test } from 'bun:test'
import {
  closePanelTab,
  openPanelTab,
  panelFile,
  rememberPanelFile,
  syncTerminalTabs,
  type PanelTab,
  type PanelTabs,
} from './panel-tabs'

const scope = 'task:alpha'
const browser: PanelTab = { scope, kind: 'browser', id: 'web', url: 'https://dev.localhost/' }
const review: PanelTab = { scope, kind: 'review', id: 'review:alpha' }
const files: PanelTab = { scope, kind: 'files', id: 'files:alpha' }
const other: PanelTab = { ...browser, id: 'other', scope: 'remote:alpha' }
const state = [browser, other, files, review].reduce<PanelTabs>(openPanelTab, {
  tabs: [],
  selected: {},
})

test('mixed tabs reuse singletons without reordering or changing the other owner', () => {
  const selected = openPanelTab(state, files)
  expect(selected.tabs).toBe(state.tabs)
  expect(selected.selected[scope]).toBe(files.id)
  const after = closePanelTab(selected, files)
  expect(after.selected).toEqual({ [scope]: browser.id, [other.scope]: other.id })
  expect(closePanelTab(after, browser).selected[scope]).toBe(review.id)
  expect(closePanelTab(after, files)).toBe(after)
  expect(closePanelTab(after, review).selected).toBe(after.selected)
})

test('terminal synchronization tracks splits, renames and closures without stealing focus', () => {
  const rows = [
    { id: 'a', label: 'shell', members: ['a', 'b'] },
    { id: 'c', label: 'watch', members: ['c'] },
  ]
  const opened = syncTerminalTabs(state, scope, rows, 'b')
  expect(opened.selected[scope]).toBe('a')
  expect(opened.tabs.length).toBe(state.tabs.length + 2)
  const selected = openPanelTab(opened, files)
  const renamed = syncTerminalTabs(selected, scope, [{ ...rows[0], label: 'build' }, rows[1]], null)
  expect(renamed.selected).toBe(selected.selected)
  expect(renamed.tabs.at(-2)?.label).toBe('build')
  const merged = syncTerminalTabs(
    opened,
    scope,
    [{ id: 'c', label: 'watch', members: ['a', 'b', 'c'] }],
    null,
  )
  expect(merged.tabs.map((tab) => tab.id)).toEqual([...state.tabs.map((tab) => tab.id), 'c'])
  expect(merged.selected[scope]).toBe('c')
  expect(syncTerminalTabs(merged, scope, [], null)).toEqual(state)
})

test('reopening Files restores a target only for its original checkout and identity', () => {
  const target = { path: 'src/menu.ts', source: 'worktree' as const }
  const remembered = rememberPanelFile(state, files.id, 'local:alpha:/work', target)
  const tab = remembered.tabs.find((item) => item.id === files.id)
  expect(tab?.label).toBe('menu.ts')
  expect(panelFile(tab, 'local:alpha:/work')).toBe(target)
  expect(panelFile(tab, 'remote:alpha:/work')).toBeNull()
  expect(panelFile(tab, 'local:alpha:/other')).toBeNull()
  const closed = closePanelTab(remembered, files)
  expect(rememberPanelFile(closed, files.id, 'local:alpha:/work', target)).toBe(closed)
})

test('a surviving split keeps the original terminal position and selection when its anchor exits', () => {
  const initial = syncTerminalTabs(
    state,
    scope,
    [{ id: 'left', label: 'shell', members: ['left', 'right'] }],
    'left',
  )
  const page = { ...browser, id: 'last' }
  const mixed = openPanelTab(initial, page)
  const focused = openPanelTab(mixed, initial.tabs.at(-1)!)
  const rows = [{ id: 'right', label: 'shell', members: ['right'] }]
  const result = syncTerminalTabs(focused, scope, rows, null)
  expect(result.tabs.at(-1)).toEqual(page)
  expect(result.tabs.at(-2)?.id).toBe('right')
  expect(result.selected[scope]).toBe('right')
  expect(syncTerminalTabs(result, scope, rows, null)).toBe(result)
})
