import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { createUnseenReplies } from './unseen-replies'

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
