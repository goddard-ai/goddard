import type { WakuClient } from '@waku/client'

export type DaemonOwner = { kind: 'local' } | { kind: 'remote'; hostId: string }
type SessionProject = { id: string; project_id: string }
type Lookup = { local(): WakuClient | null; remote(hostId: string): WakuClient | null }

/** Track catalog ownership independently of whether a daemon is currently connected. */
export function createDaemonRouting(lookup: Lookup) {
  const projects = new Map<string, Set<string>>()
  const sessions = new Map<string, Set<string>>()
  const unverifiedHosts = new Set<string>()
  const staleSessions = new Map<string, Set<string>>()
  const local: DaemonOwner = { kind: 'local' }

  // Length-safe encoding also keeps a host named "local" distinct from local.
  const key = (owner: DaemonOwner) =>
    owner.kind === 'local' ? JSON.stringify(['local']) : JSON.stringify(['remote', owner.hostId])
  const replace = (map: Map<string, Set<string>>, owner: DaemonOwner, ids: readonly string[]) => {
    map.set(key(owner), new Set(ids))
  }

  function replaceLocalCatalog(
    projectIds: readonly string[],
    sessionIds: readonly string[],
    retainedSessionIds: readonly string[] = [],
  ) {
    replace(projects, local, projectIds)
    replace(sessions, local, [...sessionIds, ...retainedSessionIds])
  }

  function replaceRemoteCatalog(
    hostId: string,
    projectIds: readonly string[],
    sessionIds: readonly string[],
    retained: readonly SessionProject[] = [],
  ) {
    const owner: DaemonOwner = { kind: 'remote', hostId }
    const projectSet = new Set(projectIds)
    const sessionSet = new Set(sessionIds)
    const stale = staleSessions.get(hostId)
    for (const session of retained)
      if (projectSet.has(session.project_id) && !stale?.has(session.id)) sessionSet.add(session.id)
    for (const id of sessionIds) stale?.delete(id)
    replace(projects, owner, projectIds)
    replace(sessions, owner, [...sessionSet])
    unverifiedHosts.delete(hostId)
  }

  function removeRemote(hostId: string) {
    const identity = key({ kind: 'remote', hostId })
    projects.delete(identity)
    sessions.delete(identity)
    unverifiedHosts.delete(hostId)
    staleSessions.delete(hostId)
  }

  function client(owner: DaemonOwner, id: string, owners: Map<string, Set<string>>): WakuClient {
    if (!owners.get(key(owner))?.has(id))
      throw new Error('The task or project owner is unknown. Reload the workspace.')
    if (owner.kind === 'remote' && unverifiedHosts.has(owner.hostId))
      throw new Error('The remote host changed. Reload its workspace before continuing.')
    const result = owner.kind === 'local' ? lookup.local() : lookup.remote(owner.hostId)
    if (!result)
      throw new Error(
        owner.kind === 'local'
          ? 'The local daemon is disconnected.'
          : 'The remote daemon is disconnected.',
      )
    return result
  }

  function claim(map: Map<string, Set<string>>, id: string, owner: DaemonOwner) {
    const identity = key(owner)
    const owned = map.get(identity) ?? new Set<string>()
    owned.add(id)
    map.set(identity, owned)
  }

  return {
    replaceLocalCatalog,
    replaceRemoteCatalog,
    removeRemote,
    invalidateRemote: (hostId: string) => {
      unverifiedHosts.add(hostId)
      const stale = staleSessions.get(hostId) ?? new Set<string>()
      for (const id of sessions.get(key({ kind: 'remote', hostId })) ?? []) stale.add(id)
      staleSessions.set(hostId, stale)
    },
    claimProject: (id: string, owner: DaemonOwner) => claim(projects, id, owner),
    claimSession: (id: string, owner: DaemonOwner) => {
      if (owner.kind === 'remote') staleSessions.get(owner.hostId)?.delete(id)
      claim(sessions, id, owner)
    },
    clientForProject: (owner: DaemonOwner, id: string) => client(owner, id, projects),
    clientForSession: (owner: DaemonOwner, id: string) => client(owner, id, sessions),
  }
}
