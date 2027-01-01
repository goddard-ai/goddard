import { useEffect, useState } from 'react'
import type { WakuClient } from '@waku/client'
import {
  inspectRewindReplacement,
  type PendingRewind,
  type createRewindWorkflow,
} from './rewind-workflow'

type Flow = ReturnType<typeof createRewindWorkflow>
type Observation = { recorded: boolean; error?: string }

// A lost send reply can leave the same client mounted through reconnect.
// Inspect only the saved identity. Never retry the prompt or clear its receipt.
export function watchRewindReplacement(
  client: WakuClient,
  flow: Flow,
  pending: PendingRewind,
  publish: (result: Observation) => void,
  settleDelays: readonly number[] = [1000, 4000, 15000],
) {
  if (pending.phase !== 'sending' || !pending.replacement) return () => {}
  let visit = 0
  let retry: ReturnType<typeof setTimeout> | undefined
  const expected = JSON.stringify(pending)
  const current = () => JSON.stringify(flow.pending(pending.target.taskId)) === expected
  async function check(epoch: number, misses = 0) {
    try {
      if (epoch !== visit || !current()) return
      const result = await inspectRewindReplacement(client, pending).then(
        (status) => ({ recorded: status === 'recorded' }),
        (cause) => ({
          recorded: false,
          error: cause instanceof Error ? cause.message : 'Could not check the replacement message.',
        }),
      )
      if (epoch !== visit || !current()) return
      publish(result)
      if (!('error' in result)) {
        // Hydration can beat a still-running send. Bound successful misses so
        // an unsent replacement doesn't keep loading the full transcript.
        const delay = settleDelays[misses]
        if (!result.recorded && delay !== undefined && epoch === visit)
          retry = setTimeout(() => void check(epoch, misses + 1), delay)
        return
      }
    } catch (cause) {
      if (epoch !== visit) return
      publish({
        recorded: false,
        error: cause instanceof Error ? cause.message : 'Could not read rewind recovery.',
      })
    }
    if (epoch === visit) retry = setTimeout(() => void check(epoch, misses), 5000)
  }
  function invalidate() {
    visit++
    clearTimeout(retry)
  }
  const stop = client.subscribeConnectionState((state) => {
    invalidate()
    publish({ recorded: false })
    if (state === 'connected') void check(visit)
  })
  return () => {
    invalidate()
    stop()
  }
}

export function useRewindReplacement(
  client: WakuClient | null,
  flow: Flow | null,
  taskId: string | null,
  pending: PendingRewind | null,
): Observation {
  const [state, setState] = useState<{
    client: WakuClient
    flow: Flow
    pending: PendingRewind
    result: Observation
  }>()
  useEffect(() => {
    setState(undefined)
    if (!client || !flow || !pending || pending.target.taskId !== taskId) return
    return watchRewindReplacement(client, flow, pending, (result) =>
      setState({ client, flow, pending, result }),
    )
  }, [client, flow, taskId, pending])
  return state && state.client === client && state.flow === flow &&
    state.pending === pending && pending.target.taskId === taskId
    ? state.result
    : { recorded: false }
}
