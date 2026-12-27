import type { WakuClient } from '@waku/client'

// The Plan tab can remount to show revised Markdown during approval.
export function wireframeReveal() {
  let pending = true
  return () => {
    const requested = pending
    pending = false
    return requested
  }
}

export function wireframePath(path: string) {
  return (
    typeof path === 'string' &&
    /\.wireframe\.(html|json)$/i.test(path) &&
    !/[\\:\0]/.test(path) &&
    path.split('/').every((part) => !!part && part !== '.' && part !== '..')
  )
}

export function wireframeDestination(path: string, plan?: string | null) {
  if (!wireframePath(path)) return null
  const stem = plan?.endsWith('.md') ? plan.slice(0, -3) : null
  return stem && (path === stem + '.wireframe.json' || path === stem + '.wireframe.html')
    ? 'plan'
    : 'file'
}

// The client object scopes task IDs even when two hosts contain the same UUID.
export function wireframeRequests(notify: () => void) {
  const clients = new Map<WakuClient, { pending: Map<string, string>; stop: () => void }>()
  function sync(active: Set<WakuClient>) {
    for (const [client, entry] of clients) {
      if (active.has(client)) continue
      entry.stop()
      clients.delete(client)
    }
    for (const client of active) {
      if (clients.has(client)) continue
      const pending = new Map<string, string>()
      const stop = client.subscribeWireframePreviews((session, path) => {
        if (!client.connected || !wireframePath(path)) return
        pending.set(session, path)
        notify()
      })
      clients.set(client, { pending, stop })
    }
  }
  return {
    sync,
    take(client: WakuClient, session: string) {
      const pending = clients.get(client)?.pending
      if (!client.connected || !pending) return
      const path = pending.get(session)
      pending.delete(session)
      return path
    },
    stop() {
      sync(new Set())
    },
  }
}
