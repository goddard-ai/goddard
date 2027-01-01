import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { createUnseenReplies, hasUnseenReply, legacyUnseenCompletions } from './unseen-replies'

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

test('first contact imports live GPUI unread stamps once and merges changes from sibling windows', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  let stored: string | null = null
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: () => stored,
      setItem: (_key: string, value: string) => {
        stored = value
      },
    },
  })
  try {
    const legacy = {
      app_state_version: 1,
      unseen_completions: { manual: 65, finished: 22, removed: 10, other: 'invalid' },
    }
    const manual = { id: 'manual', last_reply_at: null } as AgentSession
    const finished = { id: 'finished', last_reply_at: 20 } as AgentSession
    const other = { id: 'other', last_reply_at: 33 } as AgentSession
    const open = () => {
      const store = createUnseenReplies()
      store.setDaemon('profile', legacyUnseenCompletions(legacy))
      store.seed([manual, finished, other])
      return store
    }
    expect(legacyUnseenCompletions({ ...legacy, app_state_version: 2 })).toBeUndefined()
    const first = open()
    expect(first.watermarks).toEqual({ manual: -1, finished: -1, other: 33 })
    const second = open()
    first.markSeen(manual)
    second.markUnread(other)
    const reopened = open()
    expect(reopened.watermarks).toEqual({ manual: 0, finished: -1, other: -1 })
    expect(legacy.unseen_completions.manual).toBe(65)
  } finally {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
