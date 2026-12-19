import { expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload } from '@waku/client'
import { createArchiveCleanupJournal } from './archive-cleanup-journal'
function memoryStorage(): Storage {
  const values = new Map<string, string>()
  return {
    get length() {
      return values.size
    },
    clear() {
      values.clear()
    },
    getItem(key) {
      return values.get(key) ?? null
    },
    key(index) {
      return [...values.keys()][index] ?? null
    },
    removeItem(key) {
      values.delete(key)
    },
    setItem(key, value) {
      values.set(key, value)
    },
  }
}

const task = {
  id: 'a',
  project_id: 'p',
  metadata_revision: 3,
  archived_at: 42,
  workspace: { kind: 'worktree', path: '/linked' },
  title: 'private title',
} as unknown as AgentSession
function setup(receipt = task) {
  const storage = memoryStorage()
  const open = (scope = 'dev') => createArchiveCleanupJournal(storage, scope)
  const journal = open()
  journal.remember({ receipt, projectPath: '/repo' }, null)
  const recover = (sessions = [task], path = '/repo', scope = 'dev') => {
    const next = open(scope)
    next.recover({ sessions, projects: [{ id: 'p', path }] } as unknown as Extract<
      ResponsePayload,
      { type: 'taskState' }
    >)
    return next
  }
  return { storage, journal, recover }
}

test('restart uses fresh daemon data and isolates daemon scopes', () => {
  const { storage, recover } = setup()
  expect(storage.getItem(storage.key(0)!)).not.toContain('private title')
  expect(recover([task], '/repo', 'remote').pending.size).toBe(0)
  const fresh = { ...task }
  expect(recover([fresh]).pending.get('a')?.receipt).toBe(fresh)
})

test('undo, moved workspaces and changed ownership invalidate the receipt permanently', () => {
  for (const change of [
    { archived_at: null },
    { archived_at: 55 },
    { metadata_revision: 4 },
    { workspace: { kind: 'worktree', path: '/other' } },
    { workspace: { kind: 'worktree', path: '/linked', borrowed: true } },
    { workspace: { kind: 'worktree', path: '/linked', adoptedBy: 'b' } },
  ]) {
    const { recover } = setup()
    expect(recover([{ ...task, ...change } as AgentSession]).pending.size).toBe(0)
    expect(recover().pending.size).toBe(0)
  }
  expect(setup().recover([task], '/moved').pending.size).toBe(0)
  const { journal, recover } = setup()
  journal.forget('a')
  expect(recover().pending.size).toBe(0)
})

test('private sessions and ordinary local checkouts leave no durable entry', () => {
  expect(setup({ ...task, incognito: true }).storage.length).toBe(0)
  expect(setup({ ...task, workspace: { kind: 'local' } }).storage.length).toBe(0)
})

test('consumption retires every sibling even if the daemon reply is lost', () => {
  const { journal, recover } = setup()
  const second = { ...task, id: 'b' }
  journal.remember({ receipt: second, projectPath: '/repo' }, null)
  const stale = recover([task, second])
  journal.consume(['a', 'b'])
  expect(journal.pending.size).toBe(0)
  expect(recover([task, second]).pending.size).toBe(0)
  expect(() => stale.consume(['a', 'b'])).toThrow('changed elsewhere')
})
