import type { WakuClient } from '@waku/client'
import { createRemoteDaemons, type RemoteLinkFactory } from './remote-daemons'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { createRemoteStartupGate } from './remote-startup-gate'

export type RemoteWorkspace = {
  remotes: ReturnType<typeof createRemoteDaemons>
  catalogs: ReturnType<typeof createDesktopWorkspaceCatalogs>
}

type Hosts = Parameters<RemoteWorkspace['remotes']['setHosts']>[0]

export function createRemoteWorkspaceMount() {
  const gate = createRemoteStartupGate()
  return function mount(
    readHosts: () => Hosts | Promise<Hosts>,
    factory: RemoteLinkFactory,
    local: () => WakuClient | null,
    publish: (workspace: RemoteWorkspace | null) => void,
    failed: () => void,
    unconfirmed: Parameters<typeof createRemoteDaemons>[2] = () => {},
  ) {
    let active = true
    const unmount = gate.mount(
      async () => {
        const remotes = createRemoteDaemons(factory, undefined, unconfirmed)
        const catalogs = createDesktopWorkspaceCatalogs(remotes, local)
        const stop = () => {
          catalogs.dispose()
          return remotes.stop()
        }
        try {
          const hosts = await readHosts()
          if (!active) return { stop }
          remotes.setHosts(hosts)
          remotes.start()
          publish({ remotes, catalogs })
        } catch {
          // A settings read failure owns no lasting transport once stop succeeds.
          // Keep later mounts possible, but let failed cleanup block replacement.
          await stop()
          if (active) failed()
          return { stop() {} }
        }
        return { stop }
      },
      () => {
        if (active) failed()
      },
    )
    return () => {
      if (!active) return
      active = false
      unmount()
      publish(null)
    }
  }
}
