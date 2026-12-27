import { expect, test } from 'bun:test'
import { createWorkspaceTreeState, workspaceTreeState } from './workspace-tree-state'

test('tree state survives remounts but stays separate for each task and workspace', () => {
  const first = workspaceTreeState('daemon-a', 'task-a', '/project')
  first.setVisible(false)
  first.toggle('/project/src')
  expect(workspaceTreeState('daemon-a', 'task-a', '/project').getSnapshot()).toEqual({
    visible: false,
    expanded: ['/project/src'],
    width: 184,
  })
  for (const other of [
    workspaceTreeState('daemon-a', 'task-b', '/project'),
    workspaceTreeState('daemon-a', 'task-a', '/other'),
    workspaceTreeState('daemon-b', 'task-a', '/project'),
  ])
    expect(other.getSnapshot()).toEqual({ visible: true, expanded: [], width: 184 })
})

test('tree widths are retained for the task and bounded', () => {
  const tree = createWorkspaceTreeState()
  tree.setWidth(245)
  expect(tree.getSnapshot().width).toBe(245)
  tree.setWidth(500)
  expect(tree.getSnapshot().width).toBe(360)
  tree.setWidth(10)
  expect(tree.getSnapshot().width).toBe(140)
})

test('reveal expands a newly selected file without undoing a manual collapse', () => {
  const tree = createWorkspaceTreeState()
  let updates = 0
  const unsubscribe = tree.subscribe(() => updates++)
  tree.reveal('file-a', ['/project/src', '/project/src/lib'])
  tree.toggle('/project/src')
  tree.reveal('file-a', ['/project/src', '/project/src/lib'])
  expect(tree.getSnapshot().expanded).toEqual(['/project/src/lib'])
  tree.reveal('file-b', ['/project/src', '/project/src/lib'])
  expect(tree.getSnapshot().expanded).toEqual(['/project/src/lib', '/project/src'])
  expect(updates).toBe(3)
  unsubscribe()
  tree.setVisible(false)
  expect(updates).toBe(3)
})

test('explicitly revealing the same file reopens collapsed parents and keeps other folders', () => {
  const tree = createWorkspaceTreeState()
  tree.toggle('/repo/docs')
  tree.reveal('src/a.ts', ['/repo/src'])
  tree.toggle('/repo/src')
  tree.reveal('src/a.ts', ['/repo/src'], true)
  expect(tree.getSnapshot().expanded).toEqual(['/repo/docs', '/repo/src'])
})
