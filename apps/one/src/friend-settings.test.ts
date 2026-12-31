import { expect, test } from 'bun:test'
import { matchesExperiment } from './daemon-settings'
import {
  friendPreferenceKey,
  friendsEnabled,
  friendsExperiment,
  friendRequest,
  friendRows,
  matchingContacts,
  requestTitle,
  friendStatus,
  sameFriend,
} from './friend-settings'

test('Friends has a per-profile override and preserves imported settings otherwise', () => {
  expect(friendPreferenceKey('a')).not.toBe(friendPreferenceKey('b'))
  expect(friendsEnabled(null, true)).toBe(true)
  expect(friendsEnabled('invalid', false)).toBe(false)
  expect(friendsEnabled('1', false)).toBe(true)
  expect(friendsEnabled('0', true)).toBe(false)
  expect(matchesExperiment('surfaces friend', 'App surfaces', friendsExperiment('en'))).toBe(true)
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

const contacts = {
  friends: [
    { nodeId: 'one', nickname: 'Local Alias', name: 'Original', online: false, lastSeenMs: 0 },
    { nodeId: 'two', nickname: null, name: 'Second', online: true, lastSeenMs: 0 },
  ],
  incomingRequests: [{ nodeId: '12345678hidden', name: 'Taylor', atMs: 0 }],
  outgoingRequests: [{ nodeId: 'abcdefghhidden', name: 'Robin', atMs: 0 }],
  transfers: [
    {
      id: 'transfer',
      direction: 'incoming' as const,
      peerId: 'one',
      peerName: 'Taylor',
      title: 'Review bundle',
      note: 'hidden',
      status: 'done' as const,
      bytesDone: 1,
      bytesTotal: 1,
    },
  ],
}

test('Friends can be discovered by displayed nickname without narrowing the live roster', () => {
  const query = 'FRIENDS alias local'
  const filtered = matchingContacts(query, contacts)
  expect(filtered.friends).toEqual([contacts.friends[0]!])
  expect(friendRows(query, filtered).list).toBe(true)
  expect(matchingContacts('original', contacts).friends).toEqual([])
  expect(matchingContacts('second', contacts).friends).toEqual([contacts.friends[1]!])
  expect(matchingContacts('', contacts).friends).toBe(contacts.friends)
  expect(contacts.friends).toHaveLength(2)
})

test('request search uses the visible ID prefix and transfer matches stay on one row', () => {
  expect(requestTitle(contacts.incomingRequests[0]!)).toBe('Taylor · 12345678…')
  expect(matchingContacts('Taylor 5678', contacts).incoming).toEqual(contacts.incomingRequests)
  expect(matchingContacts('Robin ABCD', contacts).outgoing).toEqual(contacts.outgoingRequests)
  expect(matchingContacts('Robin 5678', contacts).incoming).toEqual([])
  const query = 'taylor review'
  const filtered = matchingContacts(query, contacts)
  expect(filtered.transfers).toEqual(contacts.transfers)
  expect(friendRows(query, filtered).transfers).toBe(true)
  expect(friendRows(query, filtered).requests).toBe(false)
  expect(matchingContacts('hidden', contacts)).toEqual(matchingContacts('', null))
  expect(matchingContacts('friends', contacts).friends).toEqual(contacts.friends)
})
