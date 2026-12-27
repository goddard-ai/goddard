import { expect, test } from 'bun:test'
import type { AgentSession, TranscriptWindow, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { emptyTaskGreeting, taskMarkDelay } from './task-placeholder'
import { createTranscriptStore } from './transcript-store'

test('the muted mark waits only for the remaining second of hydration', () => {
  expect(taskMarkDelay(50, 50)).toBe(1000)
  expect(taskMarkDelay(50, 1049)).toBe(1)
  expect(taskMarkDelay(50, 1050)).toBe(0)
  expect(taskMarkDelay(50, 6000)).toBe(0)
})

test('late hydration cannot clear the next selection’s clock and clear cancels it', async () => {
  const replies: ((value: unknown) => void)[] = []
  const client = {
    request: () => new Promise((resolve) => replies.push(resolve)),
  } as unknown as WakuClient
  const store = createTranscriptStore()
  const first = store.open(client, 'a')
  const second = store.open(client, 'b')
  const start = store.loadingSince
  expect(start).toBeNumber()
  replies[0]!({ type: 'session', session: { id: 'a' } })
  await first
  expect(store.loadingSince).toBe(start)
  replies[1]!({ type: 'session', session: { id: 'b' } })
  await second
  expect(store.loadingSince).toBeNull()
  const third = store.open(client, 'c')
  store.clear()
  expect(store.loadingSince).toBeNull()
  replies[2]!({ type: 'session', session: { id: 'c' } })
  await third
  expect(store.loadingSince).toBeNull()
})

test('only a loaded empty session gets the project greeting', () => {
  const task = newTask('project')
  const data = { kind: 'legacy' as const, session: task }
  expect(emptyTaskGreeting(task, data)).toBe(true)
  expect(emptyTaskGreeting(task, { ...data, session: { ...task, detail_loaded: false } })).toBe(
    false,
  )
  expect(emptyTaskGreeting({ ...task, boss_managed: true }, data)).toBe(false)
  expect(emptyTaskGreeting({ ...task, status: 'working' }, data)).toBe(false)
  expect(
    emptyTaskGreeting(task, {
      ...data,
      session: { ...task, turns: [{}] as AgentSession['turns'] },
    }),
  ).toBe(false)
})

test('bounded windows respect absolute history counts, live turns, queued prompts and task identity', () => {
  const task = newTask('project')
  const window = {
    sessionId: task.id,
    messageCount: 0,
    entryCount: 0,
    entries: [],
    turns: [],
    hasMoreBefore: false,
    hasMoreAfter: false,
  } as unknown as TranscriptWindow
  const data = { kind: 'window' as const, window }
  expect(emptyTaskGreeting(task, data)).toBe(true)
  for (const patch of [
    { sessionId: 'other' },
    { messageCount: 1 },
    { entryCount: 1 },
    { hasMoreBefore: true },
    { hasMoreAfter: true },
    { turns: [{}] },
    { queuedMessages: [{}] },
  ]) {
    expect(
      emptyTaskGreeting(task, { ...data, window: { ...window, ...patch } as TranscriptWindow }),
    ).toBe(false)
  }
  expect(emptyTaskGreeting(task, data, { ...task, turns: [{}] as AgentSession['turns'] })).toBe(
    false,
  )
})
