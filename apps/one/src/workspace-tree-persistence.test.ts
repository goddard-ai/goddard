import { expect, test } from 'bun:test'
import { desktopPreferencesIdentity } from './daemon-config'
import { createWorkspaceTreeState } from './workspace-tree-state'
import { persistWorkspaceTree } from './workspace-tree-persistence'

function memoryStorage() {
  const values = new Map<string, string>()
  return {
    values,
    storage: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    } as Storage,
  }
}

test('workspace tree state survives restart and is scoped by host, task and root', () => {
  const { values, storage } = memoryStorage()
  const tree = createWorkspaceTreeState()
  const stop = persistWorkspaceTree(tree, storage, 'host-a', 'task', '/repo', false)
  tree.setVisible(false)
  tree.setWidth(280)
  tree.toggle('/repo/src')
  stop()
  const fresh = createWorkspaceTreeState()
  const disconnect = persistWorkspaceTree(fresh, storage, 'host-a', 'task', '/repo', false)
  expect(fresh.getSnapshot()).toEqual({ visible: false, width: 280, expanded: ['/repo/src'] })
  disconnect()
  for (const [scope, task, root] of [
    ['host-b', 'task', '/repo'],
    ['host-a', 'other', '/repo'],
    ['host-a', 'task', '/other'],
  ]) {
    const other = createWorkspaceTreeState()
    persistWorkspaceTree(other, storage, scope!, task!, root!, false)()
    expect(other.getSnapshot()).toEqual({ visible: true, width: 184, expanded: [] })
  }
  expect(values.size).toBe(1)
})

test('late restoration preserves user actions and merges a file reveal', () => {
  const { storage } = memoryStorage()
  const first = createWorkspaceTreeState()
  const stop = persistWorkspaceTree(first, storage, 'local', 'task', '/repo', false)
  first.setVisible(true)
  first.setWidth(300)
  first.toggle('/repo/docs')
  stop()
  const current = createWorkspaceTreeState()
  current.setVisible(false)
  current.setWidth(220)
  current.reveal('file', ['/repo/src'])
  persistWorkspaceTree(current, storage, 'local', 'task', '/repo', false)()
  expect(current.getSnapshot()).toEqual({
    visible: false,
    width: 220,
    expanded: ['/repo/docs', '/repo/src'],
  })
})

test('private tasks remove prior entries and malformed storage is never overwritten', () => {
  const { values, storage } = memoryStorage()
  const tree = createWorkspaceTreeState()
  const stop = persistWorkspaceTree(tree, storage, 'local', 'task', '/repo', false)
  tree.toggle('/repo/one')
  stop()
  persistWorkspaceTree(tree, storage, 'local', 'task', '/repo', true)()
  expect(values.size).toBe(0)
  const storageKey = 'goddard.one.files-tree.v1:' + JSON.stringify(['local', 'task'])
  values.set(storageKey, 'broken')
  const cleanup = persistWorkspaceTree(tree, storage, 'local', 'task', '/repo', false)
  tree.toggle('/repo/two')
  cleanup()
  expect(values.get(storageKey)).toBe('broken')
})

test('a private preview cannot clear file tree preferences in another copy of the same task', () => {
  const { storage } = memoryStorage()
  const scope = (directory: string) =>
    desktopPreferencesIdentity({ kind: 'unconfigured' }, directory)
  const original = createWorkspaceTreeState()
  const stop = persistWorkspaceTree(original, storage, scope('/first'), 'task', '/repo', false)
  original.toggle('/repo/src')
  stop()

  const copy = createWorkspaceTreeState()
  persistWorkspaceTree(copy, storage, scope('/second'), 'task', '/repo', false)()
  expect(copy.getSnapshot().expanded).toEqual([])
  persistWorkspaceTree(copy, storage, scope('/second'), 'task', '/repo', true)()

  const reopened = createWorkspaceTreeState()
  persistWorkspaceTree(reopened, storage, scope('/first'), 'task', '/repo', false)()
  expect(reopened.getSnapshot().expanded).toEqual(['/repo/src'])
})
