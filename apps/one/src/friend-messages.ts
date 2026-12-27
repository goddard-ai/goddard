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
  snapshot?: (state: FriendsState | null) => void,
) {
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

  const stop = watchFriends(client, (state) => {
    snapshot?.(state)
    if (state) return apply(state)
    recipients = []
    cancel()
    menu(null)
  })
  return () => {
    disposed = true
    pending = null
    stop()
  }
}

// A broadcast carries a complete document and supersedes any outstanding read.
export function watchFriends(
  client: Pick<
    WakuClient,
    'subscribeFriends' | 'subscribeConnectionState' | 'request' | 'connected'
  >,
  publish: (state: FriendsState | null) => void,
  failed?: () => void,
) {
  let revision = 0
  const stopFriends = client.subscribeFriends((state) => {
    if (!client.connected) return
    revision++
    publish(state)
  })
  const stopConnection = client.subscribeConnectionState((state) => {
    const read = ++revision
    publish(null)
    if (state !== 'connected') return
    void client.request({ type: 'getFriends' }).then(
      (reply) => {
        if (read !== revision) return
        if (reply.type === 'friends') publish(reply.state)
        else failed?.()
      },
      () => {
        if (read === revision) failed?.()
      },
    )
  })
  return () => {
    revision++
    stopConnection()
    stopFriends()
  }
}
