import { sidebarAge } from './sidebar-age'
import type { FriendInfo, FriendsState } from '@waku/client'

export const friendsExperiment = {
  label: 'Friends',
  description:
    'A Settings → Friends page for friend-to-friend file transfers — share your friend code, accept incoming requests, and watch live transfer progress from a sidebar footer ring.',
  icon: 'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M13 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75',
}

export const friendCards = {
  name: ['Your display name', 'Friends see this name on your requests and file offers.'],
  code: [
    'Your friend code',
    'Share this code with someone running Goddard. Once they add you and you accept, either of you can send files.',
  ],
  add: [
    'Add a friend',
    "Paste their friend code. They'll see a request and can accept or decline.",
  ],
} as const

export function friendRows(query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  const matches = (text: string) =>
    terms.every((term) => ('friends ' + text.toLowerCase()).includes(term))
  return {
    name: matches(friendCards.name.join(' ')),
    code: matches(friendCards.code.join(' ')),
    add: matches(friendCards.add.join(' ')),
    requests: matches('requests accept decline withdraw'),
    list: matches('share send receive file peer online presence nickname'),
    transfers: matches('transfers'),
  }
}

export function friendPreferenceKey(owner: string) {
  return JSON.stringify(['goddard.one.friends.v1', owner])
}

export function friendsEnabled(saved: string | null, imported: boolean) {
  return saved === '1' || (saved !== '0' && imported)
}

export function friendRequest(code: string, state: Pick<FriendsState, 'displayName'>) {
  code = code.trim()
  if (!code.startsWith('gfr-')) return null
  return { type: 'sendFriendRequest' as const, code, name: state.displayName.trim() || 'Goddard' }
}

export function sameFriend(friends: FriendInfo[], target: FriendInfo) {
  return friends.some(
    (friend) =>
      friend.nodeId === target.nodeId &&
      friend.name === target.name &&
      (friend.nickname || '') === (target.nickname || ''),
  )
}

export function friendStatus(friend: FriendInfo, now: number) {
  const parts = []
  if (friend.nickname) parts.push(friend.name)
  parts.push(friend.online ? 'Online' : 'Unreachable')
  if (!friend.online && friend.lastSeenMs != null) {
    parts.push(`last seen ${sidebarAge(friend.lastSeenMs, now)} ago`)
  }
  return parts.join(' · ')
}
