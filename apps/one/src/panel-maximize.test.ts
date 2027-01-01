import { expect, test } from 'bun:test'
import { maximizedPanelWidth, panelExitShortcut, setMaximizedTab } from './panel-maximize'

const escape = { key: 'Escape', ctrlKey: false, shiftKey: false, altKey: false, metaKey: false }

test('maximizing a panel covers only the task column and parks with its owner', () => {
  const local = setMaximizedTab({}, 'task', 'review')
  const both = setMaximizedTab(local, 'remote', 'terminal')
  expect(both).toEqual({ task: 'review', remote: 'terminal' })
  expect(setMaximizedTab(both, 'remote')).toEqual(local)
  expect(setMaximizedTab(local, 'task')).toEqual({})
  expect(maximizedPanelWidth(1200, 252)).toBe(948)
  expect(maximizedPanelWidth(1200, 0)).toBe(1200)
  expect(maximizedPanelWidth(0, 252)).toBe(0)
})

test('Escape restores only an active panel after deeper controls have declined it', () => {
  const keys = panelExitShortcut()
  expect(keys.match(escape, false, false)).toBeNull()
  expect(keys.match(escape, true, true)).toBeNull()
  expect(keys.match({ ...escape, defaultPrevented: true }, false, true)).toBeNull()
  expect(keys.match({ ...escape, shiftKey: true }, false, true)).toBeNull()
  expect(keys.match(escape, false, true)).toBe('restore')
})

test('panel restore respects user bindings and resets chords outside the panel', () => {
  const bytes = new TextEncoder().encode(JSON.stringify({ overrides: [{
    command_id: 'editor.exit_panel_fullscreen', context: 'PanelFullscreen && !Terminal',
    operation: 'replace', sequence: [['ctrl', 'k'], ['ctrl', 'r']],
  }] })).buffer
  const keys = panelExitShortcut(bytes)
  const start = { ...escape, key: 'k', ctrlKey: true }
  const end = { ...start, key: 'r' }
  expect(keys.match(escape, false, true)).toBeNull()
  expect(keys.match(start, false, true)).toBe('prefix')
  expect(keys.match(end, false, false)).toBeNull()
  expect(keys.match(end, false, true)).toBeNull()
  expect(keys.match(start, false, true)).toBe('prefix')
  expect(keys.match(end, false, true)).toBe('restore')
})
