import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { createAttentionNavigation } from './attention-navigation'

const preferences = {
  starredIdleBeforeUnseen: false,
  preferStarredWhenNothingUnread: false,
  dormantAfterDays: null,
}

test('checking palette availability leaves the next Command-D target untouched', () => {
  const navigation = createAttentionNavigation()
  const tasks = ['a', 'b', 'c'].map((id) => ({ id, status: 'waiting' }) as AgentSession)
  const next = (selected: string, preview = false) =>
    navigation.next(tasks, [], {}, selected, preferences, preview ? 'preview' : 'next')
  expect(next('a', true)).toBe('b')
  expect(next('a', true)).toBe('b')
  expect(next('a')).toBe('b')
  expect(next('b')).toBe('c')
  navigation.reset()
  expect(next('c')).toBe('a')
  navigation.reset()
  expect(next('b')).toBe('a')
  expect(navigation.next(tasks.slice(0, 1), [], {}, 'a', preferences, 'preview')).toBeNull()
})

test('parking only restores an unread arrival or a turn settled during the visit', () => {
  const navigation = createAttentionNavigation()
  const task = { id: 'a', status: 'idle', last_reply_at: 2 } as AgentSession
  navigation.observe(task, false)
  expect(navigation.shouldMarkOnDeparture('a')).toBe(false)
  navigation.observe({ ...task, status: 'working' }, false)
  expect(navigation.shouldMarkOnDeparture('a')).toBe(false)
  navigation.observe({ ...task, status: 'failed' }, false)
  expect(navigation.shouldMarkOnDeparture('a')).toBe(true)
  navigation.observe(null, false)
  navigation.observe(task, true)
  navigation.observe(task, false)
  expect(navigation.shouldMarkOnDeparture('a')).toBe(true)
  navigation.observe({ ...task, status: 'waiting' }, true)
  expect(navigation.shouldMarkOnDeparture('a')).toBe(false)
})

test('parking never wraps, and an unrelated activation ends the chain', () => {
  const navigation = createAttentionNavigation()
  const tasks = ['a', 'b', 'c'].map((id) => ({ id, status: 'idle' }) as AgentSession)
  function park(i: number) {
    navigation.observe(tasks[i]!, true)
    return navigation.next(tasks, [], { a: -1, b: -1, c: -1 }, tasks[i]!.id, preferences, 'park')
  }
  expect(park(0)).toBe('b')
  expect(park(1)).toBe('c')
  expect(park(2)).toBeNull()
  expect(park(1)).toBe('a')
})
