import type { AgentSession } from '@waku/client'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { desktopTaskCanRestore } from './desktop-task-selection'
import { isProjectlessPath } from './projectless'

export type SwitchRow = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]
type Source = Pick<WorkspaceCatalogs, 'hosts' | 'identityFor'>

export function remoteSwitchRows(
  rows: readonly SwitchRow[],
  catalogs: Source | undefined,
  scopes: Pick<ReadonlyMap<object, string>, 'get'>,
) {
  const targets = new Map<string, RemoteTaskTarget>()
  const selectionKeys = new Map<string, string>()
  const names = new Map<string, string>()
  const tasks: AgentSession[] = []
  const loadedScopes = new Set<string>()
  const history = new Map<string, RemoteTaskTarget | null>()
  if (catalogs) {
    for (const [hostId, host] of Object.entries(catalogs.hosts)) {
      const catalog = host.catalog
      if (!catalog) continue
      for (const project of catalog.projects) {
        if (!isProjectlessPath(project.path, catalog.projectlessRoot))
          names.set(JSON.stringify([hostId, project.id]), project.name)
      }
    }
    for (const { task, target } of rows) {
      const { identity, hostId, projectId, sessionId } = target
      const scope = scopes.get(identity)
      if (!scope || catalogs.identityFor(hostId) !== identity) continue
      // Keep the transport in persisted recency. The actual wire id stays on the target.
      const id = JSON.stringify([scope, sessionId])
      targets.set(id, target)
      loadedScopes.add(scope)
      history.set(id, !task.boss_managed && desktopTaskCanRestore(task) ? target : null)
      selectionKeys.set(JSON.stringify([hostId, sessionId]), id)
      tasks.push({ ...task, id, project_id: JSON.stringify([hostId, projectId]) } as AgentSession)
    }
  }
  return {
    tasks,
    targets,
    selectionKeys,
    names,
    history: {
      // A validated history key can be waiting on a late host (undefined)
      // or excluded by the host's loaded catalog (null).
      resolve(key: string) {
        if (history.has(key)) return history.get(key)
        const [scope] = JSON.parse(key)
        return loadedScopes.has(scope) ? null : undefined
      },
      keyFor(hostId: string, identity: object, sessionId: string) {
        const key = selectionKeys.get(JSON.stringify([hostId, sessionId]))
        return key && history.get(key)?.identity === identity ? key : undefined
      },
    },
  }
}

export function currentSwitchTarget(
  original: RemoteTaskTarget,
  latest: RemoteTaskTarget | undefined,
  catalogs: Source | undefined,
) {
  return latest &&
    latest.identity === original.identity &&
    latest.hostId === original.hostId &&
    latest.projectId === original.projectId &&
    latest.sessionId === original.sessionId &&
    catalogs?.identityFor(original.hostId) === original.identity
    ? original
    : null
}
