import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { createUnseenReplies, hasUnseenReply } from './unseen-replies'

test('independent daemon stores preserve each other’s unread watermarks', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    },
  })
  try {
    const local = createUnseenReplies()
    const remote = createUnseenReplies()
    const task = { id: 'task', last_reply_at: 12 } as AgentSession
    local.setDaemon('local')
    remote.setDaemon('remote')
    local.seed([task])
    remote.seed([task])
    local.markUnread(task)
    remote.markUnread(task)
    const stored = JSON.parse(values.get('goddard.one.unseen-replies.v1')!)
    expect(stored.local.task).toBe(-1)
    expect(stored.remote.task).toBe(-1)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('switching daemon scopes retains in-memory watermarks when storage is unavailable', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Reflect.deleteProperty(globalThis, 'localStorage')
  try {
    const state = createUnseenReplies()
    const task = { id: 'task', last_reply_at: 12 } as AgentSession
    state.setDaemon('local')
    state.seed([task])
    state.markUnread(task)
    state.setDaemon('remote')
    state.seed([task])
    state.setDaemon('local')
    expect(state.watermarks.task).toBe(-1)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
  }
})

test('mark all read persists once, including manually unread tasks without replies', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  let stored: string | null = null
  let writes = 0
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: () => stored,
      setItem: (_key: string, value: string) => {
        stored = value
        writes++
      },
    },
  })
  try {
    const unread = createUnseenReplies()
    const manual = { id: 'manual', last_reply_at: null } as AgentSession
    const completed = { id: 'completed', last_reply_at: 10 } as AgentSession
    unread.setDaemon('local')
    unread.seed([manual, completed])
    unread.markUnread(manual)
    const tasks = [manual, { ...completed, last_reply_at: 20 }]
    writes = 0
    unread.markAllSeen(tasks)
    unread.markAllSeen(tasks)
    expect(writes).toBe(1)
    const restored = createUnseenReplies()
    restored.setDaemon('local')
    expect(restored.watermarks.manual).toBe(0)
    expect(restored.watermarks.completed).toBe(20)
    expect(hasUnseenReply({ ...completed, last_reply_at: 21 }, restored.watermarks)).toBe(true)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('batch unread cancels pending read timers for each member only', () => {
  const state = createUnseenReplies()
  const tasks = ['viewed', 'a', 'b'].map((id) => ({ id, last_reply_at: 2 }) as AgentSession)
  state.setDaemon('batch')
  state.seed(tasks)
  state.markManyUnread(tasks.slice(1))
  expect(tasks.map((task) => hasUnseenReply(task, state.watermarks))).toEqual([false, true, true])
  expect(tasks.map((task) => state.manualVersions[task.id] ?? 0)).toEqual([0, 1, 1])
})
