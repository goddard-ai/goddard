import { expect, test } from 'bun:test'
import {
  focusReviewTree,
  taskPanelShortcut,
  workspaceCloseTarget,
  panelChoices,
  rightPanelOpen,
  requestedTaskPanel,
} from './task-panel'

test('the right panel remains accessible with Git history disabled on macOS', () => {
  const key = {
    metaKey: true,
    altKey: true,
    ctrlKey: false,
    shiftKey: false,
    code: 'KeyB',
    key: '∫',
  }
  expect(taskPanelShortcut(key, false)).toBe('right')
  expect(taskPanelShortcut({ ...key, altKey: false, key: 'b' }, true)).toBeNull()
  expect(taskPanelShortcut({ ...key, shiftKey: true }, true)).toBeNull()
  const history = { ...key, code: 'KeyG', key: '©' }
  expect(taskPanelShortcut(history, false)).toBeNull()
  expect(taskPanelShortcut(history, true)).toBe('git')
})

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

test('Close addresses the topmost workspace layer before the window', () => {
  const empty = {
    blocked: false,
    projectFile: false,
    floating: false,
    paneFocused: false,
    mainTerminal: false,
    pasted: false,
    tab: false,
    panel: null,
  }
  const tab = { ...empty, tab: true }
  const card = { ...tab, floating: true }
  expect(workspaceCloseTarget({ ...card, blocked: true })).toBe('blocked')
  expect(workspaceCloseTarget({ ...card, projectFile: true })).toBe('project')
  expect(workspaceCloseTarget({ ...card, paneFocused: true })).toBe('pane')
  expect(workspaceCloseTarget({ ...card, panel: 'git' })).toBe('dismiss')
  expect(workspaceCloseTarget({ ...tab, panel: 'git' })).toBe('hide')
  expect(workspaceCloseTarget({ ...tab, panel: 'chooser' })).toBe('hide')
  expect(workspaceCloseTarget({ ...tab, panel: 'sync' })).toBe('blocked')
  expect(workspaceCloseTarget({ ...tab, panel: 'landing' })).toBe('blocked')
  expect(workspaceCloseTarget({ ...tab, mainTerminal: true })).toBe('main')
  expect(workspaceCloseTarget({ ...tab, pasted: true })).toBe('paste')
  expect(workspaceCloseTarget({ ...tab, panel: 'files' })).toBe('tab')
  expect(workspaceCloseTarget(tab)).toBe('tab')
  expect(workspaceCloseTarget(empty)).toBe('window')
})
