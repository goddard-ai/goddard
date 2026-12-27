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
  journal.stage({ receipt, projectPath: '/repo' }, null)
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

test('a catalog older than a concurrently saved receipt waits instead of erasing it', () => {
  const { storage } = setup()
  const journal = createArchiveCleanupJournal(storage, 'dev')
  const catalog = (row: AgentSession) =>
    ({ sessions: [row], projects: [{ id: 'p', path: '/repo' }] }) as unknown as Extract<
      ResponsePayload,
      { type: 'taskState' }
    >
  expect(journal.recover(catalog({ ...task, archived_at: null, metadata_revision: 2 }))).toBe(true)
  expect(storage.length).toBe(1)
  expect(journal.pending.size).toBe(0)
  expect(journal.recover(catalog(task))).toBe(false)
  expect(journal.pending.get('a')?.receipt).toBe(task)
})

test('sweep cleanup survives restart only while its exact dormancy receipt remains current', () => {
  const swept = { ...task, archived_at: null, dormant_at: 50, updated_at: 50, pinned_at: null }
  const storage = memoryStorage()
  const journal = createArchiveCleanupJournal(storage, 'dev')
  journal.stage({ receipt: swept, projectPath: '/repo', retirement: 'sweep' }, null)
  const catalog = (row: AgentSession) =>
    ({ sessions: [row], projects: [{ id: 'p', path: '/repo' }] }) as unknown as Extract<
      ResponsePayload,
      { type: 'taskState' }
    >
  const recovered = createArchiveCleanupJournal(storage, 'dev')
  recovered.recover(catalog(swept))
  expect(recovered.pending.get('a')?.retirement).toBe('sweep')
  const woke = createArchiveCleanupJournal(storage, 'dev')
  woke.recover(catalog({ ...swept, updated_at: 51 }))
  expect(woke.pending.size).toBe(0)
  expect(storage.length).toBe(0)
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
  const { journal, storage } = setup()
  journal.finishBatch()
  journal.stage({ receipt: { ...task, incognito: true }, projectPath: '/repo' }, null)
  expect(storage.length).toBe(0)
})

test('consumption retires every sibling even if the daemon reply is lost', () => {
  const { journal, recover } = setup()
  const second = { ...task, id: 'b' }
  journal.stage({ receipt: second, projectPath: '/repo' }, null)
  const stale = recover([task, second])
  journal.finishBatch()
  journal.consume(['a', 'b'])
  expect(journal.pending.size).toBe(0)
  expect(recover([task, second]).pending.size).toBe(0)
  expect(() => stale.consume(['a', 'b'])).toThrow('changed elsewhere')
})

test('a confirmed task survives exit during the next warning without starting live cleanup early', () => {
  const { journal, recover } = setup()
  expect(journal.pending.size).toBe(0)
  expect(recover().pending.get('a')?.recovered).toBe(true)
  journal.finishBatch()
  expect(journal.pending.get('a')?.receipt).toBe(task)
  journal.finishBatch()
  expect(journal.pending.size).toBe(1)
})

test('a sibling sharing the workspace stays held through confirmation and releases on undo', () => {
  const { journal } = setup()
  journal.finishBatch()
  journal.stage({ receipt: { ...task, id: 'b' }, projectPath: '/repo' }, null)
  expect(['a', 'b'].some(journal.isStaged)).toBe(true)
  journal.forget('b')
  expect(['a', 'b'].some(journal.isStaged)).toBe(false)
  journal.finishBatch()
  expect([...journal.pending.keys()]).toEqual(['a'])
})

test('reopening pending cleanup never replays permission to discard edits', () => {
  const { journal, recover } = setup()
  journal.stage({ receipt: task, projectPath: '/repo', committedOnly: true }, null)
  journal.finishBatch()
  expect(journal.pending.get(task.id)?.committedOnly).toBeTrue()
  const replay = recover().pending.get(task.id)
  expect(replay?.recovered).toBeTrue()
  expect(replay?.committedOnly).toBeUndefined()
})
