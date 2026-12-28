import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { useEffect } from 'react'

type Entry = { taskId: string; message: QueuedMessage; cancel: () => void; reject: () => void }
type Evidence = Pick<AgentSession, 'id' | 'messages' | 'queued_messages'>

function confirmed(session: Evidence, id: string) {
  return (
    session.messages.some((row) => row.id === id) ||
    !!session.queued_messages?.some((row) => row.id === id)
  )
}

// A saved Boss receipt acknowledges admission. The transcript or the employee
// queue must still confirm delivery, including after navigating to another task.
export function createEmployeePreviews(
  schedule = (expire: () => void) => {
    const timer = setTimeout(expire, 60_000)
    return () => clearTimeout(timer)
  },
) {
  const state = proxy<Record<string, QueuedMessage[]>>({})
  const entries = new Map<string, Entry>()
  function start(
    client: WakuClient,
    taskId: string,
    message: QueuedMessage,
    recover: () => void,
    onRejected?: () => void,
  ) {
    const { id } = message
    entries.get(id)?.cancel()
    let stop: (() => void) | undefined
    const cancel = () => {
      if (entries.get(id)?.message !== message) return
      stop?.()
      entries.delete(id)
      const rows = state[taskId]?.filter((row) => row.id !== id)
      if (rows?.length) state[taskId] = rows
      else delete state[taskId]
    }
    let rejected = false
    function reject() {
      if (!onRejected || entries.get(id)?.message !== message) return
      rejected = true
      // Provider events can race the command receipt. Only recover a saved
      // submission, since an RPC failure leaves the original draft intact.
      if (stop) {
        cancel()
        onRejected()
      }
    }
    entries.set(id, { taskId, message, cancel, reject })
    state[taskId] = [...(state[taskId] ?? []), message]
    async function expire() {
      let delivered = false
      try {
        const result = await client.request({ type: 'hydrateSession', sessionId: taskId })
        if (result.type === 'session' && result.session?.id === taskId)
          delivered = confirmed(result.session, id)
      } catch {
        // An unavailable daemon leaves delivery uncertain. Never auto-resend.
      }
      if (entries.get(id)?.message !== message) return
      cancel()
      if (!delivered) recover()
    }
    return {
      cancel,
      accepted() {
        if (!stop && entries.get(id)?.message === message) stop = schedule(expire)
        if (rejected) reject()
      },
    }
  }
  function observe(session: Evidence) {
    for (const row of state[session.id] ?? []) {
      if (confirmed(session, row.id)) entries.get(row.id)?.cancel()
    }
  }
  function lookup(taskId: string, id: string) {
    const entry = entries.get(id)
    return entry?.taskId === taskId ? entry.message : undefined
  }
  function reject(taskId: string, payload: unknown) {
    if (!payload || typeof payload !== 'object') return
    const { submissionId, hidden } = payload as Record<string, unknown>
    if (typeof submissionId !== 'string' || hidden) return
    const entry = entries.get(submissionId)
    if (entry?.taskId === taskId) entry.reject()
  }
  return { state, start, observe, lookup, reject }
}

const clients = new WeakMap<WakuClient, ReturnType<typeof createEmployeePreviews>>()
const offline = createEmployeePreviews()
export function employeePreviews(client: WakuClient) {
  let tracker = clients.get(client)
  if (!tracker) clients.set(client, (tracker = createEmployeePreviews()))
  return tracker
}

export function useEmployeePreviews(
  client: WakuClient | null | undefined,
  id: string | null | undefined,
  session?: Evidence | null,
) {
  const tracker = client ? employeePreviews(client) : offline
  const snapshot = useSnapshot(tracker.state)
  const rows = id ? snapshot[id] : undefined
  useEffect(() => {
    if (rows?.length && session && session.id === id) tracker.observe(session)
  }, [tracker, id, session, rows])
  return rows as readonly QueuedMessage[] | undefined
}
