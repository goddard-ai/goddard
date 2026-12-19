import type { WakuClient } from '@waku/client'

export type DaemonOwner = { kind: 'local' } | { kind: 'remote'; hostId: string }
type SessionProject = { id: string; project_id: string }
type Lookup = { local(): WakuClient | null; remote(hostId: string): WakuClient | null }

/** Track catalog ownership independently of whether a daemon is currently connected. */
export function createDaemonRouting(lookup: Lookup) {
  const projects = new Map<string, DaemonOwner>()
  const sessions = new Map<string, DaemonOwner>()
  const unverifiedHosts = new Set<string>()
  const staleSessions = new Map<string, Set<string>>()
  const local: DaemonOwner = { kind: 'local' }

  function replaceLocalCatalog(
    projectIds: readonly string[],
    sessionIds: readonly string[],
    retainedSessionIds: readonly string[] = [],
  ) {
    replaceLocal(projects, projectIds)
    replaceLocal(sessions, [...sessionIds, ...retainedSessionIds])
  }

  function replaceLocal(owners: Map<string, DaemonOwner>, ids: readonly string[]) {
    const reported = new Set(ids)
    for (const [id, owner] of owners)
      if (owner.kind === 'local' && !reported.has(id)) owners.delete(id)
    for (const id of reported) if (!owners.has(id)) owners.set(id, local)
  }

  function replaceRemoteCatalog(
    hostId: string,
    projectIds: readonly string[],
    sessionIds: readonly string[],
    retained: readonly SessionProject[] = [],
  ) {
    const projectSet = new Set(projectIds)
    const sessionSet = new Set(sessionIds)
    // Retained drafts from a previous endpoint cannot be claimed by a
    // replacement just because it reports the same project ID.
    const stale = staleSessions.get(hostId)
    for (const session of retained)
      if (projectSet.has(session.project_id) && !stale?.has(session.id)) sessionSet.add(session.id)
    for (const id of sessionIds) stale?.delete(id)
    replaceRemote(projects, hostId, projectSet)
    replaceRemote(sessions, hostId, sessionSet)
    unverifiedHosts.delete(hostId)
  }

  function replaceRemote(owners: Map<string, DaemonOwner>, hostId: string, ids: Set<string>) {
    for (const [id, owner] of owners)
      if (owner.kind === 'remote' && owner.hostId === hostId && !ids.has(id)) owners.delete(id)
    for (const id of ids) owners.set(id, { kind: 'remote', hostId })
  }

  function removeRemote(hostId: string) {
    for (const owners of [projects, sessions])
      for (const [id, owner] of owners)
        if (owner.kind === 'remote' && owner.hostId === hostId) owners.delete(id)
    unverifiedHosts.delete(hostId)
    staleSessions.delete(hostId)
  }

  function client(owner: DaemonOwner | undefined): WakuClient {
    if (!owner) throw new Error('The task or project owner is unknown. Reload the workspace.')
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

  return {
    replaceLocalCatalog,
    replaceRemoteCatalog,
    removeRemote,
    invalidateRemote: (hostId: string) => {
      unverifiedHosts.add(hostId)
      const stale = staleSessions.get(hostId) ?? new Set<string>()
      for (const [id, owner] of sessions)
        if (owner.kind === 'remote' && owner.hostId === hostId) stale.add(id)
      staleSessions.set(hostId, stale)
    },
    claimProject: (id: string, owner: DaemonOwner) => projects.set(id, { ...owner }),
    claimSession: (id: string, owner: DaemonOwner) => {
      if (owner.kind === 'remote') staleSessions.get(owner.hostId)?.delete(id)
      sessions.set(id, { ...owner })
    },
    projectOwner: (id: string) => {
      const owner = projects.get(id)
      return owner ? { ...owner } : undefined
    },
    sessionOwner: (id: string) => {
      const owner = sessions.get(id)
      return owner ? { ...owner } : undefined
    },
    clientForProject: (id: string) => client(projects.get(id)),
    clientForSession: (id: string) => client(sessions.get(id)),
  }
}
