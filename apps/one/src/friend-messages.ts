import type { FriendsState, WakuClient } from '@waku/client'

export type Recipient = { nodeId: string; name: string }
export type FriendPrompt = { recipient: Recipient; confirm(): void; cancel(): void }
export type FriendMenu = { recipients: Recipient[]; choose(friend: Recipient, text: string): void }

// The primary daemon owns the address book even when reading an SSH transcript.
export function watchFriendMessages(
  client: Pick<
    WakuClient,
    'subscribeFriends' | 'subscribeConnectionState' | 'request' | 'connected'
  >,
  menu: (value: FriendMenu | null) => void,
  prompt: (value: FriendPrompt | null) => void,
  report: (message: string) => void,
) {
  let generation = 0
  let revision = 0
  let recipients: Recipient[] = []
  let pending: FriendPrompt | null = null
  let disposed = false

  function cancel() {
    pending = null
    prompt(null)
  }

  function choose(recipient: Recipient, text: string) {
    if (disposed || pending || !client.connected || !recipients.includes(recipient) || !text) return
    const request: FriendPrompt = {
      recipient,
      cancel() {
        if (pending === request) cancel()
      },
      confirm() {
        if (pending !== request || disposed || !client.connected) return
        cancel()
        // A lost reply may mean the daemon already queued delivery. Never replay it.
        void client
          .request({ type: 'sendMessageToFriend', nodeId: recipient.nodeId, text })
          .then((response) => {
            if (response.type !== 'ack') throw new Error('Unexpected friend response')
          })
          .catch(() => {
            if (!disposed) report('Could not confirm the send. Check Friends before trying again.')
          })
      },
    }
    pending = request
    prompt(request)
  }

  function apply(state: FriendsState) {
    if (disposed || !client.connected) return
    revision++
    const next = state.friends.map(({ nodeId, nickname, name }) => ({
      nodeId,
      name: nickname || name,
    }))
    if (
      pending &&
      !next.some(
        (friend) =>
          friend.nodeId === pending?.recipient.nodeId && friend.name === pending.recipient.name,
      )
    )
      cancel()
    if (
      next.length === recipients.length &&
      next.every(
        (friend, i) =>
          friend.nodeId === recipients[i]?.nodeId && friend.name === recipients[i]?.name,
      )
    )
      return
    recipients = next
    menu(next.length ? { recipients, choose } : null)
  }

  const stopFriends = client.subscribeFriends(apply)
  const stopConnection = client.subscribeConnectionState((state) => {
    const visit = ++generation
    recipients = []
    cancel()
    menu(null)
    if (state !== 'connected') return
    const before = revision
    void client
      .request({ type: 'getFriends' })
      .then((reply) => {
        if (generation === visit && revision === before && reply.type === 'friends')
          apply(reply.state)
      })
      .catch(() => {
        // An unavailable sharing service must not prevent reading a transcript.
      })
  })
  return () => {
    disposed = true
    generation++
    pending = null
    stopConnection()
    stopFriends()
  }
}
