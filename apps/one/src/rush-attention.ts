import type { AgentSession, SequencedEvent, WakuClient } from '@waku/client'

export type RushTarget = {
  key: string
  task: AgentSession
  client: WakuClient
  identity: object
  enabled: boolean
}

type Tracked = {
  target: RushTarget
  lastRequest?: string
  waitingReported: boolean
  revision: number
}
type Ticket = { tracked: Tracked; ready: boolean }

function requestId(event: SequencedEvent) {
  const { kind, payload } = event.event
  if (
    !payload ||
    typeof payload !== 'object' ||
    Array.isArray(payload) ||
    typeof payload.requestId !== 'string'
  )
    return
  if (
    kind !== 'permission' &&
    !(kind === 'userInputRequested' && Array.isArray(payload.questions) && payload.questions.length)
  )
    return
  return JSON.stringify([event.epoch, event.runtimeId, payload.requestId])
}

function busy(task: AgentSession) {
  return ['connecting', 'working', 'waiting', 'background'].includes(task.status)
}

// Reserve FIFO positions before reading bounded catalog rows' missing turn
// details. A late reply cannot overtake, resurrect or retarget a dismissed task.
export function createRushAttention(show: (target: RushTarget | null) => void) {
  const tracked = new Map<string, Tracked>()
  const subscriptions = new Map<WakuClient, () => void>()
  let pending: Ticket[] = []
  let open: Tracked | undefined
  let displayed: RushTarget | undefined
  let selected: string | null = null
  let blocked = false

  function eligible(entry: Tracked) {
    const { key, enabled, client } = entry.target
    return (
      enabled &&
      client.connected &&
      tracked.get(key) === entry &&
      selected !== key &&
      open !== entry
    )
  }
  function advance() {
    pending = pending.filter((item) => eligible(item.tracked))
    if (open || blocked || !pending[0]?.ready) return
    open = pending.shift()!.tracked
    displayed = open.target
    show(displayed)
  }
  function enqueue(entry: Tracked, ready = true) {
    if (!eligible(entry)) return
    const previous = pending.find((item) => item.tracked === entry)
    if (previous) {
      if (ready) previous.ready = true
      return
    }
    const ticket = { tracked: entry, ready }
    pending.push(ticket)
    return ticket
  }
  function control(client: WakuClient, event: SequencedEvent) {
    const request = requestId(event)
    if (!request) return
    for (const entry of tracked.values()) {
      const { target } = entry
      if (
        target.client !== client ||
        target.task.id !== event.sessionId ||
        entry.lastRequest === request
      )
        continue
      const reported = entry.waitingReported && !entry.lastRequest
      entry.lastRequest = request
      entry.waitingReported = true
      if (!reported) enqueue(entry)
    }
    advance()
  }
  function completion(entry: Tracked, goalStopped: boolean) {
    const ticket = enqueue(entry, false)
    if (!ticket) return
    const { task, client } = entry.target
    const revision = entry.revision
    void client
      .request({ type: 'hydrateSession', sessionId: task.id })
      .then((reply) => {
        const latest = reply.type === 'session' && reply.session
        if (
          !latest ||
          entry.revision !== revision ||
          latest.id !== task.id ||
          latest.project_id !== task.project_id ||
          latest.archived_at != null ||
          (latest.history_generation ?? 0) !== (task.history_generation ?? 0) ||
          busy(latest)
        )
          return
        const turn = latest.turns.at(-1)
        const continuing = latest.queued_messages?.length || latest.thread_goal?.status === 'active'
        ticket.ready ||=
          turn?.status === 'failed' ||
          (!continuing && (turn?.status === 'completed' || (goalStopped && !!latest.thread_goal)))
      })
      .catch(() => {})
      .finally(() => {
        if (!ticket.ready) pending = pending.filter((item) => item !== ticket)
        advance()
      })
  }
  function observe(targets: RushTarget[], selection: string | null, defer = false) {
    selected = selection
    blocked = defer
    const keep = new Set<Tracked>()
    const clients = new Set<WakuClient>()
    for (const target of targets) {
      const { task, key, client, identity, enabled } = target
      if (task.archived_at != null || !client.connected) continue
      const old = tracked.get(key)
      const same = old?.target.client === client && old.target.identity === identity
      if (!enabled && !(same && old === open)) continue
      const entry: Tracked = same ? old : { target, revision: 0, waitingReported: false }
      const before = same ? old.target.task : undefined
      entry.target = target
      tracked.set(key, entry)
      keep.add(entry)
      clients.add(client)
      if (
        before?.status !== task.status ||
        before?.thread_goal?.status !== task.thread_goal?.status
      ) {
        entry.revision++
        pending = pending.filter((item) => item.tracked !== entry || item.ready)
        if (task.status === 'waiting') {
          if (!entry.waitingReported) enqueue(entry)
          entry.waitingReported = true
        } else {
          entry.waitingReported = false
          entry.lastRequest = undefined
        }
        const goalStopped =
          before?.thread_goal?.status === 'active' &&
          !!task.thread_goal &&
          task.thread_goal.status !== 'active'
        if (before && !busy(task) && (busy(before) || goalStopped)) completion(entry, goalStopped)
      }
    }
    for (const [key, entry] of tracked) if (!keep.has(entry)) tracked.delete(key)
    for (const [client, off] of subscriptions)
      if (!clients.has(client)) {
        off()
        subscriptions.delete(client)
      }
    for (const client of clients)
      if (!subscriptions.has(client))
        subscriptions.set(
          client,
          client.subscribeRuntimeControls((event) => control(client, event)),
        )
    if (open && (!keep.has(open) || selected === open.target.key)) {
      displayed = undefined
      open = undefined
      show(null)
    }
    advance()
  }
  return {
    observe,
    dismiss(page: RushTarget) {
      if (displayed !== page || !open) return
      displayed = undefined
      open = undefined
      show(null)
      advance()
    },
    clear() {
      for (const off of subscriptions.values()) off()
      subscriptions.clear()
      tracked.clear()
      pending = []
      displayed = undefined
      open = undefined
    },
  }
}
