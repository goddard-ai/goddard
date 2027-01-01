import { expect, test } from 'bun:test'
import {
  closePanelTab,
  gitPanelTab,
  gitTabMessage,
  openPanelTab,
  openPanelDocument,
  panelFile,
  panelTabKey,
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

test('Git keeps one draft per open tab across switches and forgets it when closed', () => {
  const git = gitPanelTab(scope)
  const opened = openPanelTab(state, git)
  git.draft.current = { owner: 'checkout', branch: 'topic', message: 'work in progress' }
  const switched = openPanelTab(opened, files)
  const reopened = openPanelTab(switched, gitPanelTab(scope))
  expect(reopened.selected[scope]).toBe(git.id)
  expect(reopened.tabs.filter(tab => tab.kind === 'git')).toEqual([git])
  expect(gitPanelTab(other.scope).draft.current).toBeNull()
  const closed = closePanelTab(reopened, git)
  expect(closed.selected[scope]).toBe(review.id)
  const fresh = openPanelTab(closed, gitPanelTab(scope))
  expect(fresh.tabs.find(tab => tab.kind === 'git')?.draft.current).toBeNull()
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

test('a maximized terminal follows repeated anchor exits, but never a merge destination', () => {
  const group = (...members: string[]) => ({ id: members[0], members, label: 'shell' })
  const opened = syncTerminalTabs(state, scope, [group('a', 'b', 'c'), group('d')], 'a')
  const selected = (tabs: PanelTabs) => tabs.tabs.find(tab => tab.id === tabs.selected[scope])!
  const key = panelTabKey(selected(opened))
  const first = syncTerminalTabs(opened, scope, [group('b', 'c'), group('d')], null)
  const second = syncTerminalTabs(first, scope, [group('c'), group('d')], null)
  expect(selected(first).id).toBe('b')
  expect(selected(second).id).toBe('c')
  expect(panelTabKey(selected(first))).toBe(key)
  expect(panelTabKey(selected(second))).toBe(key)
  const merged = syncTerminalTabs(second, scope, [group('d', 'c')], 'c')
  expect(selected(merged).id).toBe('d')
  expect(panelTabKey(selected(merged))).toBe('d')
  expect(panelTabKey(selected(merged))).not.toBe(key)
})

test('finder inserts first, revisits files in place and refreshes jump positions', () => {
  const target = { path: 'src/a.ts', source: 'worktree' as const }
  const first = openPanelDocument(state, scope, 'owner', target, true)
  expect(first.tabs[0].label).toBe('a.ts')
  const second = openPanelDocument(first, scope, 'owner', { ...target, path: 'b.ts' }, true)
  const positioned = { ...target, position: { id: 'new', line: 4, column: 2 } }
  const again = openPanelDocument(second, scope, 'owner', positioned, true)
  expect(again.tabs.map((tab) => tab.id)).toEqual(second.tabs.map((tab) => tab.id))
  expect(again.selected[scope]).toBe(first.tabs[0].id)
  expect(again.tabs[1].file?.target).toBe(positioned)
  const tree = rememberPanelFile(state, files.id, 'owner', target)
  const reused = openPanelDocument(tree, scope, 'owner', positioned, true)
  expect(reused.selected[scope]).toBe(files.id)
  expect(reused.tabs.length).toBe(state.tabs.length)
  expect(reused.selected[other.scope]).toBe(other.id)
})

test('tree navigation replaces a clean document and folds it into an existing tab', () => {
  const a = { path: 'a', source: 'worktree' as const }
  const b = { ...a, path: 'b' }
  const first = openPanelDocument(state, scope, 'owner', a, false)
  const replaced = rememberPanelFile(first, first.selected[scope], 'owner', b)
  expect(replaced.tabs.at(-1)?.file?.target).toBe(b)
  expect(replaced.tabs.length).toBe(first.tabs.length)
  const both = openPanelDocument(first, scope, 'owner', b, true)
  const merged = rememberPanelFile(both, both.selected[scope], 'owner', a)
  expect(merged).toEqual(first)
  expect(rememberPanelFile(both, first.selected[scope], 'owner', b)).toBe(both)
})

test('dirty files and historical revisions survive navigation into another file', () => {
  const a = { path: 'a', source: 'worktree' as const }
  const b = { ...a, path: 'b' }
  const first = openPanelDocument(state, scope, 'owner', a, false)
  const dirty = rememberPanelFile(first, first.selected[scope], 'owner', b, true)
  expect(dirty.tabs.at(-2)?.file?.target).toBe(a)
  expect(dirty.tabs.at(-1)?.file?.target).toBe(b)
  const historical = openPanelDocument(
    first,
    scope,
    'owner',
    { ...a, source: 'base', ref: 'main' },
    false,
  )
  const moved = rememberPanelFile(historical, historical.selected[scope], 'owner', b)
  expect(moved.tabs.slice(-3).map((tab) => tab.label)).toEqual(['a', 'a (main)', 'b'])
  const tree = rememberPanelFile(openPanelTab(state, files), files.id, 'owner', a)
  const preserved = rememberPanelFile(tree, files.id, 'owner', b, true)
  expect(preserved.tabs.find((item) => item.id === files.id)?.file?.target).toBe(a)
  expect(preserved.tabs.at(-1)?.file?.target).toBe(b)
})

test('terminal tabs follow command icons across anchor replacement without retaining the script', () => {
  const named = { id: 'a', label: 'Build', members: ['a', 'b'], commandIcon: 'zap' as const }
  const opened = syncTerminalTabs(state, scope, [named], 'a')
  expect(opened.tabs.at(-1)?.commandIcon).toBe('zap')
  const changed = syncTerminalTabs(opened, scope, [{ ...named, commandIcon: 'command' }], null)
  expect(changed.tabs.at(-1)?.commandIcon).toBe('command')
  const shell = syncTerminalTabs(changed, scope, [{ id: 'b', label: 'Shell', members: ['b'] }], null)
  expect(shell.tabs.at(-1)?.commandIcon).toBeUndefined()
  expect(shell.selected[scope]).toBe('b')
})

test('a parked commit message follows the reviewed checkout and the live branch', () => {
  const draft = { owner: 'original', branch: 'topic', message: 'fix checkout' }
  expect(gitTabMessage(draft, 'original', undefined)).toBeNull()
  expect(gitTabMessage(draft, 'original', 'other')).toBeNull()
  expect(gitTabMessage(draft, 'changed ownership', 'topic')).toBeNull()
  expect(gitTabMessage(draft, 'original', 'topic')).toBe('fix checkout')
  expect(gitTabMessage({ ...draft, message: '' }, 'original', 'topic')).toBe('')
})
