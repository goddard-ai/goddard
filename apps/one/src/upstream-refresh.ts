import type { WakuClient } from '@waku/client'
import { invalidateCheckout } from './workspace-invalidation'

const interval = 60_000
type Attempt = { at: number; pending?: Promise<void> }
const attempts = new WeakMap<WakuClient, Map<string, Attempt>>()

// Match maybe_fetch_upstream: throttle attempts (including failures) per
// checkout and branch, and keep the last known counts if Git is offline.
export function refreshUpstream(
  client: WakuClient,
  cwd: string,
  base: string,
  now = Date.now(),
): Promise<void> | undefined {
  if (!client.connected || !base) return
  const records = attempts.get(client) ?? new Map<string, Attempt>()
  attempts.set(client, records)
  const key = JSON.stringify([cwd, base])
  const previous = records.get(key)
  if (previous?.pending || (previous && now - previous.at < interval)) return previous.pending
  for (const [id, record] of records) {
    if (!record.pending && now - record.at >= interval) records.delete(id)
  }
  const attempt: Attempt = { at: now }
  records.set(key, attempt)
  let interrupted = false
  const stop = client.subscribeConnectionState((state) => {
    if (state !== 'connected') interrupted = true
  })
  attempt.pending = client
    .request({
      type: 'workspace',
      operation: { type: 'fetchUpstream', cwd, base },
    })
    .then((reply) => {
      if (
        !interrupted &&
        client.connected &&
        reply.type === 'workspace' &&
        reply.result.type === 'bool' &&
        reply.result.value
      )
        invalidateCheckout(client, cwd)
    })
    .catch(() => {
      // Fetch failures never block a read or trigger an automatic sync.
    })
    .finally(() => {
      stop()
      attempt.pending = undefined
    })
  return attempt.pending
}
