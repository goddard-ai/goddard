import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import type { createRemoteDaemons } from './remote-daemons'
import { remoteDraftStore } from './remote-composer'

// One draft store per transport identity. Reconnects reuse pending edits, but
// editing the endpoint behind a saved host ID must never forward those edits.
export function bindRemoteDrafts(remotes: ReturnType<typeof createRemoteDaemons>) {
  const bindings = new Map<string, { client: WakuClient; identity: object }>()
  function sync() {
    for (const [id, binding] of bindings) {
      if (
        remotes.clientFor(id) !== binding.client ||
        remotes.identityFor(id) !== binding.identity
      ) {
        remoteDraftStore(binding.identity).setClient(null)
        bindings.delete(id)
      }
    }
    for (const id of Object.keys(remotes.state.hosts)) {
      const client = remotes.clientFor(id)
      const identity = remotes.identityFor(id)
      if (!client || !identity || bindings.has(id)) continue
      bindings.set(id, { client, identity })
      const drafts = remoteDraftStore(identity)
      drafts.setClient(client)
      void drafts.load()
    }
  }
  const unsubscribe = subscribe(remotes.state, sync, true)
  sync()
  return () => {
    unsubscribe()
    for (const binding of bindings.values()) {
      remoteDraftStore(binding.identity).setClient(null)
    }
    bindings.clear()
  }
}

export async function flushRemoteDrafts(remotes?: ReturnType<typeof createRemoteDaemons>) {
  if (!remotes) return
  const saves: Promise<void>[] = []
  for (const id of Object.keys(remotes.state.hosts)) {
    const identity = remotes.identityFor(id)
    if (identity && remotes.clientFor(id)?.connected)
      saves.push(remoteDraftStore(identity).flushDirty())
  }
  await Promise.allSettled(saves)
}
