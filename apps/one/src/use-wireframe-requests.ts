import type { WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { useState, useEffect } from 'react'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { wireframeRequests } from './wireframe-requests'

export function useWireframeRequests(
  desktop: WakuClient | null,
  workspace: RemoteWorkspace | null,
  enabled: boolean,
) {
  const [revision, increment] = useState(0)
  const [requests] = useState(() => wireframeRequests(() => increment((value) => value + 1)))
  useEffect(() => {
    if (!desktop || !enabled) return
    const refresh = () => {
      const active = new Set([desktop])
      if (workspace) {
        for (const [id, host] of Object.entries(workspace.remotes.state.hosts)) {
          const client = workspace.remotes.clientFor(id)
          if (client && host.phase === 'connected') active.add(client)
        }
      }
      requests.sync(active)
    }
    const stop = workspace && subscribe(workspace.remotes.state, refresh, true)
    refresh()
    return () => {
      stop?.()
      requests.stop()
    }
  }, [enabled, desktop, workspace, requests])
  return { enabled, revision, requests }
}
