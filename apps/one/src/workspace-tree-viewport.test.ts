import { expect, test } from 'bun:test'
import { createWorkspaceTreeState, workspaceTreeState } from './workspace-tree-state'
import { workspaceTreeViewport } from './workspace-tree-viewport'

const noSelection = () => {
  throw new Error('unexpected reveal')
}

test('Files restores a partial row after native layout and daemon data in either order', () => {
  for (const first of ['content', 'height'] as const) {
    const tree = createWorkspaceTreeState()
    tree.setOffset(317)
    const view = workspaceTreeViewport(tree)
    view.scroll(0)
    view[first] = first === 'height' ? 120 : 900
    expect(view.resolve(30, undefined, noSelection)).toBeNull()
    view.height = 120
    view.content = 900
    expect(view.resolve(0, undefined, noSelection)).toBeNull()
    expect(view.resolve(30, undefined, noSelection)).toBe(317)
    view.scroll(112)
    expect(view.resolve(30, undefined, noSelection)).toBeNull()
    expect(tree.getOffset()).toBe(112)
  }
})

test('Files waits for expanded rows and reveals only the clipped edge once per request', () => {
  const tree = createWorkspaceTreeState()
  tree.setOffset(105)
  const view = workspaceTreeViewport(tree)
  view.height = 120
  view.content = 150
  expect(view.resolve(30, 1, noSelection)).toBeNull()
  view.content = 900
  expect(view.resolve(30, 1, () => 4)).toBe(105)
  expect(view.resolve(30, 2, () => 7)).toBe(120)
  view.scroll(450)
  expect(view.resolve(30, 2, noSelection)).toBeNull()
  expect(view.resolve(30, 3, () => 7)).toBe(210)
  expect(view.resolve(30, 4, () => -1)).toBeNull()
  expect(view.resolve(30, 4, noSelection)).toBeNull()
  expect(tree.getOffset()).toBe(210)
})

test('Files offsets survive preview remounts, clamp to shorter trees and never publish to persistence', () => {
  const tree = workspaceTreeState('local', 'scroll-task', '/repo')
  let updates = 0
  const unsubscribe = tree.subscribe(() => updates++)
  const view = workspaceTreeViewport(tree)
  view.height = 120
  view.content = 900
  expect(view.resolve(30, undefined, noSelection)).toBeNull()
  view.scroll(600)
  for (const other of [
    workspaceTreeState('ssh', 'scroll-task', '/repo'),
    workspaceTreeState('local', 'other-task', '/repo'),
    workspaceTreeState('local', 'scroll-task', '/other'),
  ])
    expect(other.getOffset()).toBe(0)
  const preview = workspaceTreeViewport(workspaceTreeState('local', 'scroll-task', '/repo'))
  preview.height = 120
  preview.content = 180
  expect(preview.resolve(6, undefined, noSelection)).toBe(60)
  expect(tree.getOffset()).toBe(60)
  expect(updates).toBe(0)
  unsubscribe()
})
