import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import type { createDaemonServiceRegistry } from './daemon-services'
import type { createRemoteDaemons } from './remote-daemons'
import { remoteDraftStore } from './remote-composer'

/** Host IDs are stable across reconnects and distinct from local daemon addresses. */
export function remoteServiceIdentity(hostId: string): string {
  return JSON.stringify(['remote', hostId])
}

/** Bind each host's services to its current transport without owning that transport. */
export function bindRemoteDaemonServices(
  remotes: ReturnType<typeof createRemoteDaemons>,
  registry: ReturnType<typeof createDaemonServiceRegistry>,
) {
  const bindings = new Map<string, { client: WakuClient; identity: object; unbind(): void }>()
  function sync() {
    for (const [id, binding] of bindings) {
      if (
        remotes.clientFor(id) !== binding.client ||
        remotes.identityFor(id) !== binding.identity
      ) {
        binding.unbind()
        remoteDraftStore(binding.identity).setClient(null)
        bindings.delete(id)
      }
    }
    for (const id of Object.keys(remotes.state.hosts)) {
      const client = remotes.clientFor(id)
      const identity = remotes.identityFor(id)
      if (!client || !identity || bindings.has(id)) continue
      const services = registry.forDaemon(remoteServiceIdentity(id))
      const unbind = services.bindClient(client, () => remotes.clientFor(id) === client)
      bindings.set(id, { client, identity, unbind })
      void services.drafts.load()
      // Composer drafts use the transport identity, so a repointed host ID
      // cannot inherit an earlier host's in-memory edits.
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
      binding.unbind()
      remoteDraftStore(binding.identity).setClient(null)
    }
    bindings.clear()
  }
}
