import { expect, test } from 'bun:test'
import { createWorkspaceTreeState, workspaceTreeState } from './workspace-tree-state'

test('tree state survives remounts but stays separate for each task and workspace', () => {
  const first = workspaceTreeState('daemon-a', 'task-a', '/project')
  first.setVisible(true)
  first.toggle('/project/src')
  expect(workspaceTreeState('daemon-a', 'task-a', '/project').getSnapshot()).toEqual({
    visible: true,
    expanded: ['/project/src'],
  })
  for (const other of [
    workspaceTreeState('daemon-a', 'task-b', '/project'),
    workspaceTreeState('daemon-a', 'task-a', '/other'),
    workspaceTreeState('daemon-b', 'task-a', '/project'),
  ])
    expect(other.getSnapshot()).toEqual({ visible: false, expanded: [] })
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
  tree.setVisible(true)
  expect(updates).toBe(3)
})
