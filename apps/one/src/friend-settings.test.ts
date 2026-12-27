import { expect, test } from 'bun:test'
import { matchesExperiment } from './daemon-settings'
import {
  friendPreferenceKey,
  friendsEnabled,
  friendsExperiment,
  friendRequest,
  friendRows,
  friendStatus,
  sameFriend,
} from './friend-settings'

test('Friends has a per-profile override and preserves imported settings otherwise', () => {
  expect(friendPreferenceKey('a')).not.toBe(friendPreferenceKey('b'))
  expect(friendsEnabled(null, true)).toBe(true)
  expect(friendsEnabled('invalid', false)).toBe(false)
  expect(friendsEnabled('1', false)).toBe(true)
  expect(friendsEnabled('0', true)).toBe(false)
  expect(matchesExperiment('surfaces friend', 'App surfaces', friendsExperiment)).toBe(true)
  expect(friendRows('friend code').code).toBe(true)
  expect(friendRows('display name').name).toBe(true)
  expect(friendRows('accept decline').requests).toBe(true)
  expect(Object.values(friendRows('commit graph')).some(Boolean)).toBe(false)
})

test('requests use the saved display name, trim codes and ignore unrelated text', () => {
  expect(friendRequest('bad', { displayName: 'A' })).toBeNull()
  expect(friendRequest(' gfr-test\n', { displayName: '  ' })).toEqual({
    type: 'sendFriendRequest',
    code: 'gfr-test',
    name: 'Goddard',
  })
  expect(friendRequest('gfr-test', { displayName: ' A ' })?.name).toBe('A')
})

test('only identity changes invalidate a pending removal, not a presence update', () => {
  const friend = {
    nodeId: 'test',
    nickname: 'Local',
    name: 'Original',
    online: false,
    lastSeenMs: 0,
  }
  const online = { ...friend, online: true }
  expect(sameFriend([online], friend)).toBe(true)
  expect(sameFriend([], friend)).toBe(false)
  expect(sameFriend([{ ...friend, nodeId: 'other' }], friend)).toBe(false)
  expect(sameFriend([{ ...friend, name: 'New' }], friend)).toBe(false)
  expect(sameFriend([{ ...friend, nickname: null }], friend)).toBe(false)
  expect(friendStatus(friend, 3_600_000)).toBe('Original · Unreachable · last seen 1h ago')
  expect(friendStatus(online, 3_600_000)).toBe('Original · Online')
})
