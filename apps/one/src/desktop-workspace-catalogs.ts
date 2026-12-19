import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { createDaemonRouting } from './daemon-routing'
import type { createRemoteDaemons } from './remote-daemons'

/** Maintain owner-scoped routing from the catalogs the shell has actually observed. */
export function createDesktopWorkspaceCatalogs(
  remotes: ReturnType<typeof createRemoteDaemons>,
  localClient: () => WakuClient | null,
) {
  const routing = createDaemonRouting({ local: localClient, remote: remotes.clientFor })
  const knownHosts = new Set<string>()
  function sync() {
    const hosts = remotes.state.hosts
    for (const id of knownHosts) {
      if (id in hosts) continue
      routing.removeRemote(id)
      knownHosts.delete(id)
    }
    for (const [id, host] of Object.entries(hosts)) {
      knownHosts.add(id)
      if (!host.catalog) {
        // A repointed host has no confirmed catalog, even if its new endpoint
        // happens to contain IDs that belonged to the previous endpoint.
        routing.removeRemote(id)
        continue
      }
      routing.replaceRemoteCatalog(
        id,
        host.catalog.projects.map((project) => project.id),
        host.catalog.sessions.map((session) => session.id),
      )
    }
  }
  const unsubscribe = subscribe(remotes.state, sync, true)
  sync()
  return {
    routing,
    hosts: remotes.state.hosts,
    state: remotes.state,
    identityFor: remotes.identityFor,
    applyHostEdit: remotes.applyHostEdit,
    reconnectHost: (id: string) => remotes.connect(id, true),
    async connectRemoteProject(hostId: string, projectId: string, path: string) {
      const identity = remotes.identityFor(hostId)
      if (!identity) throw new Error('The remote host is unavailable.')
      if (remotes.state.hosts[hostId]?.phase !== 'connected' || !remotes.clientFor(hostId))
        await remotes.connect(hostId, true)
      const host = remotes.state.hosts[hostId]
      if (
        remotes.identityFor(hostId) !== identity ||
        host?.phase !== 'connected' ||
        !host.catalog?.projects.some((project) => project.id === projectId && project.path === path)
      )
        throw new Error('Could not connect to this remote project.')
      return {
        identity,
        client: routing.clientForProject({ kind: 'remote', hostId }, projectId),
      }
    },
    dispose: unsubscribe,
  }
}
