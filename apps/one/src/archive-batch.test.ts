import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { ArchiveWarning } from './task-archive'
import { archiveCheckout, createArchiveBatch } from './archive-batch'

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
