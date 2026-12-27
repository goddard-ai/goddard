import { useEffect, useMemo, useRef, useState } from 'react'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { remoteSwitchRows, type SwitchRow } from './remote-task-switch'

export function useRemoteTaskSwitch(workspace: RemoteWorkspace | null, rows: SwitchRow[]) {
  const scopes = useRef(new WeakMap<object, string>())
  const [revision, refresh] = useState(0)
  useEffect(() => {
    if (!workspace) return
    const { remotes } = workspace
    const hosts = new Map(rows.map(({ target }) => [target.identity, target.hostId]))
    let active = true
    const timers = new Set<ReturnType<typeof setTimeout>>()
    async function resolve(id: string, identity: object) {
      const scope = await remotes.terminalScopeFor(id, identity).catch(() => null)
      if (!active || remotes.identityFor(id) !== identity) return
      if (scope) {
        scopes.current.set(identity, scope)
        refresh((version) => version + 1)
      } else {
        const timer = setTimeout(() => {
          timers.delete(timer)
          void resolve(id, identity)
        }, 5000)
        timers.add(timer)
      }
    }
    for (const [identity, id] of hosts) {
      if (!scopes.current.has(identity)) void resolve(id, identity)
    }
    return () => {
      active = false
      for (const timer of timers) clearTimeout(timer)
    }
  }, [workspace, rows])
  return useMemo(
    () => remoteSwitchRows(rows, workspace?.catalogs, scopes.current),
    [rows, workspace, revision],
  )
}
