import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { ArchiveWarning } from './task-archive'
import { archiveCheckout, archiveUndoDestination, createArchiveBatch, remainingArchiveReceipts } from './archive-batch'

const a = { id: 'a' } as AgentSession
const b = { id: 'b' } as AgentSession

test('switching daemon rejects an open warning and drops undo even for identical task IDs', async () => {
  const old = createArchiveBatch()
  old.finish([a], false)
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
  batch.finish([a, b], false)
  batch.finish([], false)
  expect(batch.receipts).toEqual([a, b])
  batch.finish([{ ...a }], true)
  expect(batch.receipts).toEqual([b])
  batch.finish([b], true)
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
