import { expect, test } from 'bun:test'
import {
  focusReviewTree,
  panelShortcutAvailable,
  workspaceCloseTarget,
  panelChoices,
  rightPanelOpen,
  requestedTaskPanel,
} from './task-panel'

test('a late review takes focus only from its own loading panel', () => {
  const panel = {} as HTMLElement
  const composer = {} as HTMLElement
  let focused = 0
  const tree = {
    closest: ((selector: string) =>
      selector === 'aside' ? panel : null) as HTMLElement['closest'],
    focus: () => {
      focused++
    },
  }
  focusReviewTree(tree, composer)
  focusReviewTree(tree, null)
  focusReviewTree(null, panel)
  expect(focused).toBe(0)
  focusReviewTree(tree, panel)
  expect(focused).toBe(1)
})

test('task surfaces keep the desktop order and restrict managed work to the browser', () => {
  expect(panelChoices(false, true).map((item) => item.label)).toEqual([
    'Browser',
    'Terminal',
    'Files',
    'Review',
  ])
  expect(panelChoices(true, true).map((item) => item.id)).toEqual(['browser'])
  expect(panelChoices(false, false).map((item) => item.id)).toEqual(['browser', 'files', 'review'])
})

test('direct review and file requests skip the chooser without replacing a recovery operation', () => {
  for (const panel of ['chooser', 'files', 'right'] as const) {
    expect(rightPanelOpen(panel)).toBe(true)
    expect(requestedTaskPanel(panel)).toBe('right')
  }
  expect(requestedTaskPanel(null)).toBe('right')
  for (const panel of ['landing', 'sync', 'git'] as const) {
    expect(rightPanelOpen(panel)).toBe(false)
    expect(requestedTaskPanel(panel)).toBe(panel)
  }
})

test('surface cards and the add-tab menu use the desktop language without changing IDs', () => {
  const japanese = panelChoices(false, true, 'ja')
  expect(japanese.map(item => item.label)).toEqual(['ブラウザ', 'ターミナル', 'ファイル', 'レビュー'])
  expect(japanese.at(-1)).toEqual({ id: 'review', label: 'レビュー', description: 'ファイルの変更をレビューします' })
  const chinese = panelChoices(false, false, 'zh-CN')
  expect(chinese.map(item => item.id)).toEqual(['browser', 'files', 'review'])
  expect(chinese.at(-1)?.label).toBe('审阅')
  expect(panelChoices(true, true, 'ja')).toEqual(japanese.slice(0, 1))
})

test('Close addresses the topmost workspace layer before the window', () => {
  const empty = {
    blocked: false,
    projectFile: false,
    floating: false,
    paneFocused: false,
    mainTerminal: false,
    tab: false,
    mode: null,
  }
  const tab = { ...empty, tab: true }
  const card = { ...tab, floating: true }
  expect(workspaceCloseTarget({ ...card, blocked: true })).toBe('blocked')
  expect(workspaceCloseTarget({ ...card, projectFile: true })).toBe('project')
  expect(workspaceCloseTarget({ ...card, paneFocused: true })).toBe('pane')
  expect(workspaceCloseTarget({ ...card, mode: 'git' })).toBe('dismiss')
  expect(workspaceCloseTarget({ ...tab, mode: 'git' })).toBe('hide')
  expect(workspaceCloseTarget({ ...tab, mode: undefined })).toBe('tab')
  expect(workspaceCloseTarget({ ...empty, mode: 'git', mainTerminal: true })).toBe('hide')
  expect(workspaceCloseTarget({ ...tab, mode: 'chooser' })).toBe('hide')
  expect(workspaceCloseTarget({ ...tab, mode: 'sync' })).toBe('blocked')
  expect(workspaceCloseTarget({ ...tab, mode: 'landing' })).toBe('blocked')
  expect(workspaceCloseTarget({ ...tab, mainTerminal: true })).toBe('main')
  expect(workspaceCloseTarget({ ...tab, mode: 'files' })).toBe('tab')
  expect(workspaceCloseTarget(tab)).toBe('tab')
  expect(workspaceCloseTarget(empty)).toBe('window')
})

test('right panel shortcuts can reopen existing tabs independently of Git availability', () => {
  expect(panelShortcutAvailable('right', false, true, 0)).toBe(true)
  expect(panelShortcutAvailable('git', false, true, 0)).toBe(false)
  expect(panelShortcutAvailable('git', true, true, 0)).toBe(true)
  expect(panelShortcutAvailable('git', true, false, 1)).toBe(false)
  expect(panelShortcutAvailable('right', false, false, 1)).toBe(true)
  expect(panelShortcutAvailable('right', true, false, 0)).toBe(false)
})
