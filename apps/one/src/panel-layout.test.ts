import { expect, test } from 'bun:test'
import {
  encodePanelLayout,
  legacyPanelSessions,
  panelFileOwner,
  panelLayoutKey,
  panelTaskEligible,
  readPanelLayout,
  restorePanelTabs,
  type PanelOwner,
} from './panel-layout'
import { gitPanelTab, panelTabKey, syncTerminalTabs, rememberPanelSource, type PanelTab } from './panel-tabs'

const owner: PanelOwner = {
  scope: 'task:t',
  storageScope: 'local',
  treeScope: 'local',
  task: 't',
  cwd: '/work',
  local: true,
}
const { scope } = owner
const shell = 'c50000aa-0000-4000-8000-111111111111'
const savedFileOwner = panelFileOwner('local', 't', '/work', false)
const tabs: PanelTab[] = [
  {
    scope,
    kind: 'files',
    id: 'files:' + scope,
    file: {
      owner: savedFileOwner,
      target: {
        path: 'src/main.ts',
        source: 'worktree',
        root: '/work',
        position: { id: 'caret', line: 90, column: 2 },
      },
    },
  },
  {
    scope,
    kind: 'browser',
    id: 'web',
    label: 'secret title',
    url: 'http://localhost:3000/?secret',
  },
  { scope, kind: 'terminal', id: shell, label: 'secret job' },
  { scope, kind: 'review', id: 'review:' + scope },
  { scope: 'task:elsewhere', kind: 'review', id: 'elsewhere' },
]
function read(raw: string | null, legacy?: Record<string, unknown>, target = owner, git = true) {
  return readPanelLayout(
    { getItem: (key) => (key === panelLayoutKey(target) ? raw : null) },
    target,
    legacy,
    (id, old) => (old ? (id === 'old' ? shell : undefined) : id === shell ? id : undefined),
    git,
  )
}

test('restore remaps selection past runtime surfaces and omits browser data, titles and carets', () => {
  const raw = encodePanelLayout(owner, tabs, shell, undefined)
  expect(JSON.parse(raw)).toEqual({
    visible: true,
    git_panel_open: false,
    surfaces: ['files', { terminal: shell }, 'diff'],
    active_surface: 1,
    file: { path: 'src/main.ts', source: 'worktree', root: '/work' },
  })
  const saved = read(raw)!
  expect(saved.selected).toBe(shell)
  expect(saved.tabs.map((item) => item.kind)).toEqual(['files', 'terminal', 'review'])
  expect(saved.tabs[0].file?.owner).toBe(savedFileOwner)
  expect(read(encodePanelLayout(owner, tabs, 'web', undefined))?.selected).toBe(tabs[0].id)
  expect(read(encodePanelLayout(owner, [tabs[1]], 'web', undefined))?.mode).toBe('chooser')
})
test('Git tabs stay in memory and do not move the persisted selection', () => {
  const git = gitPanelTab(owner.scope)
  git.draft.current = { owner: 'checkout', branch: 'topic', message: 'private message' }
  const raw = encodePanelLayout(owner, [git, ...tabs], shell, undefined)
  expect(raw).not.toContain('private message')
  expect(read(raw)?.selected).toBe(shell)
  expect(read(raw)?.tabs.map(tab => tab.kind)).toEqual(['files', 'terminal', 'review'])
  expect(read(encodePanelLayout(owner, [git], git.id, undefined))?.mode).toBe('chooser')
})
test('hidden layouts and Git visibility remain independent of tab selection', () => {
  expect(read(encodePanelLayout(owner, tabs, shell, null))?.mode).toBeNull()
  const raw = encodePanelLayout(owner, tabs, shell, 'git')
  expect(read(raw)?.mode).toBe('git')
  expect(read(raw, undefined, owner, false)?.mode).toBeNull()
  expect(read(raw)?.selected).toBe(shell)
})
test('imports local GPUI tabs once and remaps only owned live terminals', () => {
  const legacy = legacyPanelSessions({
    app_state_version: 1,
    right_panel_sessions: {
      t: {
        visible: true,
        surfaces: [
          { terminal: 'missing' },
          'diff',
          { terminal: 'old' },
          { file_at_ref: { path: 'docs/readme.md', git_ref: 'main' } },
        ],
        active_surface: 2,
      },
    },
  })
  const saved = read(null, legacy)!
  expect(saved.tabs.map((item) => item.kind)).toEqual(['review', 'terminal', 'files'])
  expect(saved.selected).toBe(shell)
  expect(saved.tabs.at(-1)?.file?.target).toEqual({
    path: 'docs/readme.md',
    source: 'base',
    ref: 'main',
  })
  expect(read(null, legacy, { ...owner, local: false })).toBeNull()
  expect(read(encodePanelLayout(owner, [], undefined, null), legacy)?.tabs).toEqual([])
  expect(
    legacyPanelSessions({ app_state_version: 2, right_panel_sessions: legacy }),
  ).toBeUndefined()
})
test('checkout, daemon, and privacy boundaries apply before restoring task state', () => {
  for (const key of ['cwd', 'task', 'storageScope'] as const)
    expect(panelLayoutKey({ ...owner, [key]: 'other' })).not.toBe(panelLayoutKey(owner))
  expect(panelTaskEligible({})).toBe(true)
  for (const task of [
    { incognito: true },
    { boss_managed: true },
    { archived_at: 0 },
    { friend_peer_id: 'peer' },
  ])
    expect(panelTaskEligible(task)).toBe(false)
  const raw = encodePanelLayout({ ...owner, treeScope: 'new-host' }, tabs, shell, undefined)
  expect(JSON.parse(raw).file).toBeUndefined()
  for (const path of ['/out', '../out', 'a/../../out', 'x\\foo', 'bad\0name']) {
    const restored = read(null, { t: { surfaces: ['files'], files_selected_path: path } })
    expect(restored?.tabs[0].file).toBeUndefined()
  }
})
test('late restore preserves user actions and damaged data never triggers a legacy fallback', () => {
  const saved = read(encodePanelLayout(owner, tabs, shell, undefined))!
  const live = { tabs: [tabs[1]], selected: { [scope]: 'web' } }
  expect(restorePanelTabs(live, scope, saved)).toBe(live)
  const other = { tabs: [tabs[4]], selected: { 'task:elsewhere': 'elsewhere' } }
  expect(restorePanelTabs(other, scope, saved).selected).toEqual({
    ...other.selected,
    [scope]: shell,
  })
  for (const invalid of [
    '{',
    '{}',
    '{"visible":true,"git_panel_open":false,"surfaces":["future"]}',
  ])
    expect(() => read(invalid, { t: { surfaces: ['diff'] } })).toThrow()
})

test('review restores stable sources and ignores transient turn and commit references', () => {
  const id = tabs[3].id
  const state = rememberPanelSource({ tabs, selected: { [scope]: id } }, id, 'staged')
  expect(rememberPanelSource(state, id, 'staged')).toBe(state)
  const raw = encodePanelLayout(owner, state.tabs, id, undefined)
  expect(read(raw)?.tabs.at(-1)?.reviewSource).toBe('staged')
  const legacy = (diff_source: unknown) =>
    read(null, { t: { surfaces: ['diff'], diff_source } })?.tabs[0].reviewSource
  expect(legacy('branch')).toBe('branch')
  expect(legacy('last_turn')).toBeUndefined()
  expect(legacy({ commit: 'abc' })).toBeUndefined()
})

test('GPUI file tabs and multiple revisions keep their identity, order and selection after another launch', () => {
  const saved = read(null, {
    t: {
      visible: true,
      files_selected_path: 'readme.md',
      active_surface: 4,
      surfaces: [
        'files',
        { file: 'a.ts' },
        { file_at_ref: { path: 'a.ts', git_ref: 'main' } },
        { file: '../bad' },
        { file_at_ref: { path: 'a.ts', git_ref: 'release' } },
        { file: 'a.ts' },
      ],
    },
  })!
  expect(saved.tabs.map((tab) => tab.label)).toEqual([
    'readme.md',
    'a.ts',
    'a.ts (main)',
    'a.ts (release)',
  ])
  expect(saved.selected).toBe(saved.tabs[3].id)
  expect(saved.tabs[0].document).toBeUndefined()
  const raw = encodePanelLayout(owner, saved.tabs, saved.selected, saved.mode)
  expect(read(raw)).toEqual(saved)
  const foreign = encodePanelLayout(
    { ...owner, treeScope: 'elsewhere' },
    saved.tabs,
    saved.selected,
    saved.mode,
  )
  expect(JSON.parse(foreign).surfaces).toEqual(['files'])
})

test('only a matching visible saved surface restores maximized, including its file detail', () => {
  for (const index of [0, 2, 3]) {
    const tab = tabs[index]
    const raw = encodePanelLayout(owner, tabs, tab.id, undefined, true)
    expect(read(raw)?.maximized).toBe(tab.id)
    const layout = JSON.parse(raw)
    expect(read(JSON.stringify({ ...layout, visible: false }))?.maximized).toBeUndefined()
    expect(read(JSON.stringify({ ...layout, active_surface: index === 0 ? 1 : 0 }))?.maximized).toBeUndefined()
    expect(read(JSON.stringify({ ...layout, fullscreen: { ...layout.fullscreen, detail: 'other' } }))?.maximized).toBeUndefined()
  }
  const git = gitPanelTab(scope)
  for (const tab of [git, tabs[1]]) {
    const raw = encodePanelLayout(owner, [...tabs, git], tab.id, undefined, true)
    expect(JSON.parse(raw).fullscreen).toBeUndefined()
    expect(read(raw)?.maximized).toBeUndefined()
  }
})

test('GPUI fullscreen terminal state follows the remapped terminal, never a fallback tab', () => {
  const saved = { visible: true, active_surface: 1, surfaces: ['files', { terminal: 'old' }],
    fullscreen: { surface: { terminal: 'old' }, detail: null } }
  expect(read(null, { t: saved })?.maximized).toBe(shell)
  expect(read(null, { t: { ...saved, surfaces: ['files', { terminal: 'missing' }] } })?.maximized).toBeUndefined()
})

test('a maximized split saves its surviving shell and never restores a departed anchor', () => {
  const original = 'c50000aa-0000-4000-8000-222222222222'
  const initial = syncTerminalTabs({ tabs: [], selected: {} }, scope,
    [{ id: original, label: 'shell', members: [original, shell] }], original)
  const next = syncTerminalTabs(initial, scope, [{ id: shell, label: 'shell', members: [shell] }], null)
  const expanded = panelTabKey(next.tabs[0]) === panelTabKey(initial.tabs[0])
  const raw = encodePanelLayout(owner, next.tabs, next.selected[scope], undefined, expanded)
  expect(raw).not.toContain(original)
  const restored = read(raw)!
  expect(restored.selected).toBe(shell)
  expect(restored.maximized).toBe(panelTabKey(restored.tabs[0]))
})

test('remote tabs retain order, selection and maximization while the transport is unresolved', () => {
  const remote = { ...owner, local: false, storageScope: 'host', scope: 'remote:t' }
  const strip = tabs.filter(tab => tab.scope === scope).map(tab => ({ ...tab, scope: remote.scope }))
  const raw = encodePanelLayout(remote, strip, shell, undefined, shell)
  const saved = read(raw, undefined, remote)!
  const initial = restorePanelTabs({ tabs: [], selected: {} }, remote.scope, saved)
  const waiting = syncTerminalTabs(initial, remote.scope, [], null, true)
  expect(waiting).toBe(initial)
  expect(saved.maximized).toBe(shell)
  expect(encodePanelLayout(remote, waiting.tabs, waiting.selected[remote.scope], saved.mode, saved.maximized)).toBe(raw)

  const recovered = syncTerminalTabs(waiting, remote.scope, [
    { id: shell, label: 'restored', members: [shell, 'child'] },
  ], null)
  expect(recovered.tabs.map(tab => tab.kind)).toEqual(['files', 'terminal', 'review'])
  expect(recovered.tabs[1].members).toEqual([shell, 'child'])
  expect(recovered.selected[remote.scope]).toBe(shell)
  expect(panelTabKey(recovered.tabs[1])).toBe(saved.maximized)
  const missing = syncTerminalTabs(waiting, remote.scope, [], null)
  expect(missing.tabs.map(tab => tab.kind)).toEqual(['files', 'review'])
  expect(missing.selected[remote.scope]).not.toBe(shell)
})

test('live tabs remain usable and closable during late remote restoration', () => {
  const saved = read(encodePanelLayout(owner, tabs, shell, undefined))!
  const initial = restorePanelTabs({ tabs: [], selected: {} }, scope, saved)
  const live = { id: 'new', label: 'live', members: ['new'] }
  const opened = syncTerminalTabs(initial, scope, [live], live.id, true)
  expect(opened.selected[scope]).toBe(live.id)
  expect(opened.tabs[1].id).toBe(shell)
  const closed = syncTerminalTabs(opened, scope, [], null, true)
  expect(closed.tabs).toEqual(initial.tabs)
  const merged = syncTerminalTabs(opened, scope, [
    live, { id: shell, members: [shell], label: 'saved' },
  ], null)
  expect(merged.selected[scope]).toBe(live.id)
  expect(merged.tabs.map(tab => tab.id)).toEqual([...initial.tabs.map(tab => tab.id), live.id])
})
