import {
  reduceRuntimeEvent,
  type AgentSession,
  type SequencedEvent,
  type WakuClient,
} from '@waku/client'

export type WatchTarget = {
  nodeId: string
  originUrl: string
  sessionId: string
  peerName: string
  title: string
}
export type WatchSnapshot = { session: AgentSession; closed?: boolean }

export type WatchList = {
  client: WakuClient
  targets: readonly WatchTarget[]
  selected?: WatchTarget
}

export function sameWatch(a: WatchTarget, b: WatchTarget) {
  return a.sessionId === b.sessionId && a.nodeId === b.nodeId && a.originUrl === b.originUrl
}

// The daemon keys unwatch by session ID alone. Keep the original target
// object on reselection so the view's subscription stays attached.
export function selectWatch(list: WatchList | undefined, client: WakuClient, target: WatchTarget) {
  const targets = list?.client === client ? list.targets : []
  const existing = targets.find((item) => item.sessionId === target.sessionId)
  if (existing && !sameWatch(existing, target)) return undefined
  return {
    client,
    targets: existing ? targets : [...targets, target],
    selected: existing ?? target,
  }
}

export function removeWatch(list: WatchList | undefined, target: WatchTarget) {
  if (!list?.targets.includes(target)) return list
  const targets = list.targets.filter((item) => item !== target)
  if (!targets.length) return undefined
  return { ...list, targets, selected: list.selected === target ? undefined : list.selected }
}

export function watchLabel(peerName: string, closed?: boolean) {
  if (closed === true) return peerName + ' stopped sharing this session'
  if (closed === false) return 'The connection to this session ended.'
  return 'Watching ' + peerName + "'s session — read-only"
}

// Unwatch is keyed by session alone. Finish a previous detach before asking
// the daemon for a new snapshot of the same session.
const releases = new WeakMap<WakuClient, Map<string, Promise<void>>>()

export function watchSession(
  client: WakuClient,
  target: WatchTarget,
  publish: (state: WatchSnapshot) => void,
  fail: () => void,
) {
  const { sessionId, nodeId, originUrl } = target
  const slots = releases.get(client) ?? new Map<string, Promise<void>>()
  releases.set(client, slots)
  const previous = slots.get(sessionId)
  let stopped = false
  let requested = false
  let accepted = false
  let ended = false
  let session: AgentSession | undefined
  let closed: boolean | undefined
  const queued: SequencedEvent[] = []
  const cursors = new Map<string, number>()
  function end(revoked: boolean) {
    if (stopped || closed !== undefined) return
    closed = revoked
    if (session) publish({ session, closed })
  }
  function receive(event: SequencedEvent) {
    if (stopped || closed !== undefined || !requested || event.sessionId !== sessionId) return
    if (!session) {
      if (queued.length >= 512) {
        end(false)
        return
      }
      queued.push(event)
      return
    }
    const key = event.runtimeId + ':' + event.epoch
    if (event.sequence <= (cursors.get(key) ?? -1)) return
    cursors.set(key, event.sequence)
    if (event.event.kind === 'processExited' || event.event.kind === 'promptContextMarked') return
    try {
      session = reduceRuntimeEvent(session, event).session
      publish({ session })
    } catch {
      end(false)
    }
  }
  const feed = client.friendSessionFeed(sessionId, receive, (revoked) => {
    if (requested) {
      ended = true
      end(revoked)
    }
  })
  const offFeed = feed.subscribeConnectionState((status) => {
    if (requested && status === 'disconnected') end(false)
  })
  const offPrimary = client.subscribeConnectionState((status) => {
    if (status !== 'connected') end(false)
  })
  async function start() {
    if (previous) await previous
    if (stopped) return
    if (!client.connected || closed !== undefined) throw new Error('Offline')
    await feed.connect()
    if (stopped) return
    if (!client.connected || closed !== undefined) throw new Error('Offline')
    requested = true
    const reply = await feed.request({ type: 'watchFriendSession', nodeId, originUrl, sessionId })
    if (reply.type !== 'friendSession' || reply.session.id !== sessionId)
      throw new Error('Unexpected session')
    accepted = true
    if (stopped) return
    session = { ...reply.session, detail_loaded: true }
    publish({ session, closed })
    for (const event of queued) receive(event)
    queued.length = 0
  }
  const ready = start().catch(() => {
    feed.disconnect()
    if (!stopped) fail()
  })
  return () => {
    if (stopped) return
    stopped = true
    offPrimary()
    offFeed()
    if (!requested) feed.disconnect()
    const release = ready.then(async () => {
      try {
        // An already-watching rejection means another viewer owns it.
        const owner = feed.connected ? feed : client
        if (accepted && !ended && owner.connected)
          await owner.request({ type: 'unwatchFriendSession', sessionId }, undefined, undefined, {
            timeoutMs: 5000,
          })
      } catch {
        // Never issue a delayed unwatch against a later visit.
      } finally {
        feed.disconnect()
      }
    })
    slots.set(sessionId, release)
    void release.then(() => {
      if (slots.get(sessionId) === release) slots.delete(sessionId)
    })
  }
}
