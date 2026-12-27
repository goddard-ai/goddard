import type { AgentSession, ResponsePayload } from '@waku/client'
import type { SyncProject } from './palette-sync'
import { isProjectlessPath } from './projectless'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
export type RemovalTarget = Pick<SyncProject, 'client' | 'current' | 'cwd' | 'projectId' | 'remote'>

export function removedTaskIds(tasks: readonly AgentSession[], projectId: string) {
  const children = new Map<string, string[]>()
  const ids = new Set<string>()
  for (const task of tasks) {
    if (task.project_id === projectId) ids.add(task.id)
    if (!task.side_chat_of) continue
    const siblings = children.get(task.side_chat_of) ?? []
    siblings.push(task.id)
    children.set(task.side_chat_of, siblings)
  }
  // The daemon also retires side chats, including descendants in another project.
  for (const id of ids) for (const child of children.get(id) ?? []) ids.add(child)
  return ids
}

export function withoutRemovedProject(state: Catalog, projectId: string) {
  const ids = removedTaskIds(state.sessions, projectId)
  return {
    ...state,
    projects: state.projects.filter((row) => row.id !== projectId),
    sessions: state.sessions.filter((row) => !ids.has(row.id)),
  }
}

export async function removeCatalogProject(
  target: RemovalTarget,
  checkTasks: (ids: Set<string>) => void,
) {
  const { client, remote, cwd } = target
  // Remote palette keys include the host. Only the daemon's UUID belongs on the wire.
  const projectId = remote?.projectId ?? target.projectId
  const stale = 'The project or its connection changed. Choose the project again.'
  if (!target.current()) throw new Error(stale)
  const catalog = await client.request({ type: 'loadTaskState' })
  if (catalog.type !== 'taskState' || !target.current()) throw new Error(stale)
  const project = catalog.projects.find((row) => row.id === projectId)
  if (
    !project ||
    catalog.projectlessRoot === undefined ||
    project.path !== cwd ||
    project.kind === 'friends' ||
    isProjectlessPath(project.path, catalog.projectlessRoot)
  )
    throw new Error(stale)
  const ids = removedTaskIds(catalog.sessions, projectId)
  checkTasks(ids)
  const reply = await client.request({ type: 'removeProject', projectId })
  if (reply.type !== 'ack') throw new Error('The daemon did not confirm project removal.')
  return { projectId, ids }
}
