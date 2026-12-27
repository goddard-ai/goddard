import { expect, test } from 'bun:test'
import { createWorkspaceTreeState } from './workspace-tree-state'
import {
  fileEditorLayout,
  filesWidthLimit,
  readDesktopPanelWidth,
  reviewPanelWidth,
  writeDesktopPanelWidth,
} from './desktop-files-layout'

test('the Files panel migrates the right-panel width independently per preview scope', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const legacy = () => ({ app_state_version: 1, right_panel_width: 612, sidebar_width: 310 })
  expect(readDesktopPanelWidth(storage, 'scope-a', 'files', legacy)).toBe(612)
  writeDesktopPanelWidth(storage, 'scope-a', 'files', 500)
  expect(readDesktopPanelWidth(storage, 'scope-a', 'files', legacy)).toBe(500)
  expect(readDesktopPanelWidth(storage, 'scope-b', 'files', legacy)).toBe(612)
  expect(readDesktopPanelWidth(storage, 'scope-b', 'files')).toBeNull()
})

test('the Files panel width accounts for the visible sidebar and main column', () => {
  expect(filesWidthLimit(1380, 252)).toBe(768)
  expect(filesWidthLimit(1380, 0)).toBe(1000)
  expect(filesWidthLimit(700, 252)).toBe(280)
})

test('Git imports its own legacy width or the shared width from pre-split state', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const legacy = () => ({ app_state_version: 1, right_panel_width: 612, git_panel_width: 382 })
  expect(readDesktopPanelWidth(storage, 'scope', 'git', legacy)).toBe(382)
  expect(readDesktopPanelWidth(storage, 'scope', 'files', legacy)).toBe(612)
  expect(
    readDesktopPanelWidth(storage, 'scope', 'git', () => ({
      app_state_version: 1,
      right_panel_width: 640,
    })),
  ).toBe(640)
  writeDesktopPanelWidth(storage, 'scope', 'git', 420)
  expect(readDesktopPanelWidth(storage, 'scope', 'git', legacy)).toBe(420)
  expect(readDesktopPanelWidth(storage, 'scope', 'files', legacy)).toBe(612)
})

test('review starts wide and honors a narrower user resize within the available space', () => {
  expect(reviewPanelWidth(null, false, 1000)).toBe(820)
  expect(reviewPanelWidth(900, false, 1000)).toBe(900)
  expect(reviewPanelWidth(400, false, 600)).toBe(600)
  expect(reviewPanelWidth(440, true, 600)).toBe(440)
  expect(reviewPanelWidth(700, true, 500)).toBe(500)
})

function editorPanel(initial: number | null = null) {
  let width = initial
  const layout = fileEditorLayout((next) => {
    width = typeof next === 'number' ? next : next(width)
  })
  return { ...layout, width: () => width }
}

test('first editor reserves room for the tree even when hidden and never narrows a wider panel', () => {
  const tree = createWorkspaceTreeState()
  tree.setVisible(false)
  const panel = editorPanel()
  panel.open(tree, true)
  expect(panel.width()).toBe(684)
  const wide = editorPanel(930)
  wide.open(tree, true)
  expect(wide.width()).toBe(930)
  tree.setWidth(360)
  const restored = editorPanel(320)
  restored.open(tree, true)
  expect(restored.width()).toBe(860)
})

test('opening more files or returning to the same task respects manual resizing', () => {
  const tree = createWorkspaceTreeState()
  const panel = editorPanel()
  panel.open(tree, true)
  panel.resize(410)
  panel.open(tree, true)
  expect(panel.width()).toBe(410)
  const other = createWorkspaceTreeState()
  other.setWidth(240)
  panel.open(other, true)
  expect(panel.width()).toBe(740)
  panel.resize(420)
  panel.open(tree, true)
  expect(panel.width()).toBe(420)
})

test('late SSH tree restoration can widen once unless the user already resized', () => {
  const tree = createWorkspaceTreeState()
  const automatic = editorPanel()
  const manual = editorPanel()
  automatic.open(tree, false)
  manual.open(tree, false)
  manual.resize(380)
  tree.restore({ width: 300, visible: true, expanded: [] })
  automatic.open(tree, true)
  manual.open(tree, true)
  expect(automatic.width()).toBe(800)
  expect(manual.width()).toBe(380)
})
