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
    navigation.next(tasks, [], {}, selected, preferences, preview)
  expect(next('a', true)).toBe('b')
  expect(next('a', true)).toBe('b')
  expect(next('a')).toBe('b')
  expect(next('b')).toBe('c')
  navigation.reset()
  expect(next('c')).toBe('a')
  navigation.reset()
  expect(next('b')).toBe('a')
  expect(navigation.next(tasks.slice(0, 1), [], {}, 'a', preferences, true)).toBeNull()
})
