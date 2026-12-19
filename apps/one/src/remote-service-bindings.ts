import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import type { createDaemonServiceRegistry } from './daemon-services'
import type { createRemoteDaemons } from './remote-daemons'

/** Host IDs are stable across reconnects and distinct from local daemon addresses. */
export function remoteServiceIdentity(hostId: string): string {
  return JSON.stringify(['remote', hostId])
}

/** Bind each host's services to its current transport without owning that transport. */
export function bindRemoteDaemonServices(
  remotes: ReturnType<typeof createRemoteDaemons>,
  registry: ReturnType<typeof createDaemonServiceRegistry>,
) {
  const bindings = new Map<string, { client: WakuClient; unbind(): void }>()
  function sync() {
    for (const [id, binding] of bindings) {
      if (remotes.clientFor(id) !== binding.client) {
        binding.unbind()
        bindings.delete(id)
      }
    }
    for (const id of Object.keys(remotes.state.hosts)) {
      const client = remotes.clientFor(id)
      if (!client || bindings.has(id)) continue
      const services = registry.forDaemon(remoteServiceIdentity(id))
      const unbind = services.bindClient(client, () => remotes.clientFor(id) === client)
      bindings.set(id, { client, unbind })
      void services.drafts.load()
    }
  }
  const unsubscribe = subscribe(remotes.state, sync, true)
  sync()
  return () => {
    unsubscribe()
    for (const binding of bindings.values()) binding.unbind()
    bindings.clear()
  }
}
