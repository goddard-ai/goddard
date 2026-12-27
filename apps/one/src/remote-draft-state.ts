import type { AgentSession } from '@waku/client'

// Draft metadata, including private task identity, must survive a composer remount
// but must never follow a host whose transport configuration was replaced.
const hosts = new WeakMap<object, Map<string, AgentSession>>()

export function remoteDraftState(identity: object, projectId: string, create: () => AgentSession) {
  let projects = hosts.get(identity)
  if (!projects) hosts.set(identity, (projects = new Map()))
  let draft = projects.get(projectId)
  if (!draft) projects.set(projectId, (draft = create()))
  return draft
}

export function saveRemoteDraftState(identity: object, projectId: string, draft: AgentSession) {
  let projects = hosts.get(identity)
  if (!projects) hosts.set(identity, (projects = new Map()))
  projects.set(projectId, draft)
}

export function peekRemoteDraftState(identity: object, projectId: string) {
  return hosts.get(identity)?.get(projectId)
}

export function forgetRemoteProjectDrafts(identity: object, projectId: string) {
  const drafts = hosts.get(identity)
  if (!drafts) return
  for (const [key, draft] of drafts) {
    if (draft.project_id === projectId) drafts.delete(key)
  }
}

export function remoteDraftsForHost(identity: object): Iterable<AgentSession> {
  return hosts.get(identity)?.values() ?? []
}
