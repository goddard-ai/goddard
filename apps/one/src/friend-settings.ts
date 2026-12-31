import { desktopText, type DesktopLocale } from './desktop-language'
import { sidebarAge } from './sidebar-age'
import type { FriendInfo, FriendsState } from '@waku/client'

export function friendsExperiment(locale: DesktopLocale) {
  return {
    label: desktopText(locale, 'experiments.friends_title'),
    description: desktopText(locale, 'experiments.friends_description'),
    icon: 'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M13 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75',
  }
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

function friendMatcher(query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  return (text: string) => terms.every((term) => ('friends ' + text.toLowerCase()).includes(term))
}

export function requestTitle({ name, nodeId }: { name: string; nodeId: string }) {
  return name + ' · ' + nodeId.slice(0, 8) + '…'
}

// Keep the full snapshot for actions and identity checks. Only the rendered
// lists are filtered, using the same names and short IDs as the desktop.
export function matchingContacts(
  query: string,
  state: Pick<
    FriendsState,
    'friends' | 'incomingRequests' | 'outgoingRequests' | 'transfers'
  > | null,
) {
  if (!query.trim() || !state) {
    return {
      friends: state?.friends ?? [],
      incoming: state?.incomingRequests ?? [],
      outgoing: state?.outgoingRequests ?? [],
      transfers: state?.transfers ?? [],
    }
  }
  const matches = friendMatcher(query)
  const requests = (item: FriendsState['incomingRequests'][number]) => matches(requestTitle(item))
  return {
    friends: state.friends.filter((friend) => matches(friend.nickname || friend.name)),
    incoming: state.incomingRequests.filter(requests),
    outgoing: state.outgoingRequests.filter(requests),
    transfers: state.transfers.filter((transfer) =>
      matches(transfer.title + ' · ' + transfer.peerName),
    ),
  }
}

export function friendRows(query: string, contacts?: ReturnType<typeof matchingContacts>) {
  const matches = friendMatcher(query)
  return {
    name: matches(friendCards.name.join(' ')),
    code: matches(friendCards.code.join(' ')),
    add: matches(friendCards.add.join(' ')),
    requests:
      matches('requests accept decline withdraw') ||
      !!contacts?.incoming.length ||
      !!contacts?.outgoing.length,
    list:
      matches('share send receive file peer online presence nickname') ||
      !!contacts?.friends.length,
    transfers: matches('transfers') || !!contacts?.transfers.length,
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
