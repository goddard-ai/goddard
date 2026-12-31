import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { RemoteArchive } from './remote-archive'
import type { ArchiveWarning } from './task-archive'
import { archiveCheckout, archiveUndoDestination, createArchiveBatch, remainingArchiveReceipts } from './archive-batch'

const a = { id: 'a' } as AgentSession
const b = { id: 'b' } as AgentSession

test('switching daemon rejects an open warning and drops undo even for identical task IDs', async () => {
  const old = createArchiveBatch()
  old.record([a])
  const prompt = { task: a } as ArchiveWarning
  const answer = old.confirm(prompt)
  old.close()
  expect(await answer).toBe(false)
  expect(old.receipts).toEqual([])
  const next = createArchiveBatch()
  expect(next.receipts).toEqual([])
  const fresh = { task: a } as ArchiveWarning
  const pending = next.confirm(fresh)
  expect(next.respond(prompt, true)).toBe(false)
  expect(next.respond(fresh, false)).toBe(true)
  expect(await pending).toBe(false)
})

test('partial undo retains failures and empty batches preserve the last archive', () => {
  const batch = createArchiveBatch()
  batch.record([a, b])
  batch.record([])
  expect(batch.receipts).toEqual([a, b])
  batch.forget([{ ...a }])
  expect(batch.receipts).toEqual([b])
  batch.forget([b])
  expect(batch.receipts).toEqual([])
})

test('archive links use only the local task checkout, even with identical paths on another host', () => {
  const task = {
    ...a,
    workspace: { kind: 'worktree', path: '/work/topic checkout/', name: 'topic' },
  } as AgentSession
  expect(archiveCheckout(task, false)).toBe('/work/topic checkout')
  expect(archiveCheckout(task, true)).toBeNull()
  expect(archiveCheckout(a, false)).toBeNull()
  for (const path of ['relative', '/', '/bad\0path']) {
    expect(
      archiveCheckout({ ...task, workspace: { kind: 'worktree', path, name: 'topic' } }, false),
    ).toBeNull()
  }
})

test('toast and palette Undo visit a single task but only the palette visits the last in a batch', () => {
  for (const source of ['toast', 'palette'] as const) {
    expect(archiveUndoDestination(source, 1, [a])).toBe(a)
    expect(archiveUndoDestination(source, 1, [])).toBeUndefined()
  }
  expect(archiveUndoDestination('toast', 2, [a, b])).toBeUndefined()
  expect(archiveUndoDestination('toast', 2, [a])).toBeUndefined()
  expect(archiveUndoDestination('palette', 2, [a, b])).toBe(b)
  expect(archiveUndoDestination('palette', 2, [a])).toBe(a)
})

test('Undo keeps original archive order and excludes removed, restored or replaced receipts', () => {
  const first = { ...a, project_id: 'p', archived_at: 5, metadata_revision: 4 }
  const second = { ...b, project_id: 'p', archived_at: 6, metadata_revision: 8 }
  const receipts = [first, second]
  expect(remainingArchiveReceipts(receipts, [second, first])).toEqual(receipts)
  expect(remainingArchiveReceipts(receipts, [second])).toEqual([second])
  expect(remainingArchiveReceipts(receipts, undefined)).toEqual([])
  const stale = { ...first, archived_at: null, metadata_revision: 3 }
  expect(remainingArchiveReceipts(receipts, [stale, second])).toEqual(receipts)
  for (const change of [{ archived_at: null }, { project_id: 'other' }, { archived_at: 9 }, { metadata_revision: 5 }]) {
    const remaining = remainingArchiveReceipts(receipts, [second, { ...first, ...change }])
    expect(remaining).toEqual([second])
    expect(archiveUndoDestination('toast', remaining.length, [b])).toBe(b)
  }
})

test('a visible archive offer grows in order and the next offer starts fresh after dismissal', () => {
  const batch = createArchiveBatch()
  const c = { id: 'c' } as AgentSession
  batch.record([a])
  const first = batch.receipts
  batch.record([b, c], undefined, first)
  expect(first).toEqual([a])
  expect(batch.receipts).toEqual([a, b, c])
  const newer = { ...a, metadata_revision: 4 }
  batch.record([newer], undefined, [a, c])
  expect(batch.receipts).toEqual([c, newer])
  batch.record([b])
  expect(batch.receipts).toEqual([b])
})

test('each remote member keeps its own restore operation across grouping and partial undo', async () => {
  const batch = createArchiveBatch()
  const identity = {}
  const restored: string[] = []
  function operation(expected: AgentSession): RemoteArchive {
    return Object.assign(async (task: AgentSession) => {
      expect(task).toBe(expected)
      restored.push(task.id)
      return task
    }, { identity, hostId: 'east', sessions: () => [a, b] })
  }
  const first = operation(a)
  const second = operation(b)
  batch.record([a], first)
  batch.record([b], second, batch.receipts)
  expect(batch.remoteOwner).toBe(first)
  batch.forget([a])
  batch.forget([a], {})
  expect(batch.receipts).toEqual([a, b])
  for (const receipt of batch.receipts) {
    await batch.remoteFor(receipt)!(receipt, true, async () => false, () => true, () => {})
  }
  expect(restored).toEqual(['a', 'b'])
  batch.forget([a], identity)
  expect(batch.remoteFor(a)).toBeUndefined()
  expect(batch.remoteOwner).toBe(second)
  expect(batch.receipts).toEqual([b])
  batch.close()
  expect(batch.remoteFor(b)).toBeUndefined()
})

test('archive offers never join across local, remote or replaced daemon identities', () => {
  const batch = createArchiveBatch()
  const owner = (identity: object, hostId = 'east') =>
    Object.assign(async () => null, { identity, hostId, sessions: () => [] })
  const identity = {}
  batch.record([a])
  batch.record([b], owner(identity), batch.receipts)
  expect(batch.receipts).toEqual([b])
  batch.record([a], owner(identity, 'west'), batch.receipts)
  expect(batch.receipts).toEqual([a])
  batch.record([b], owner({}, 'west'), batch.receipts)
  expect(batch.receipts).toEqual([b])
  batch.record([a], undefined, batch.receipts)
  expect(batch.receipts).toEqual([a])
  expect(batch.remoteOwner).toBeUndefined()
  expect(batch.remoteFor(b)).toBeUndefined()
})
