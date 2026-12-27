import type { ProjectName } from './project-display-names'
import type { AgentSession, Project, SessionMessageMatch, WakuClient } from '@waku/client'
import {
  resolveNamedSearchProject,
  scopeSessionSearchProjects,
  type SessionMessageSearchQuery,
} from '@waku/client/session-search'
import type { RemotePaletteTask } from './remote-palette'

const connections = new WeakMap<WakuClient, number>()
let sequence = 0

export function paletteProjectIds(
  filters: readonly string[],
  projects: readonly Project[],
  remoteTasks: ReadonlyMap<string, RemotePaletteTask>,
  projectName: ProjectName,
) {
  if (!filters.length) return new Set<string>()
  const projectIds = new Set(
    filters
      .map(
        (value) =>
          resolveNamedSearchProject(projects, value) ??
          projects.find((item) => projectName(item.id)?.toLowerCase() === value.toLowerCase())?.id,
      )
      .filter((id): id is string => id != null),
  )
  for (const { task, project, projectLabel, target } of remoteTasks.values()) {
    if (
      filters.some(
        (value) =>
          value === target.projectId ||
          value.toLowerCase() === project?.toLowerCase() ||
          value.toLowerCase() === projectLabel?.toLowerCase(),
      )
    )
      projectIds.add(task.project_id)
  }
  return projectIds
}

export function paletteSearchJobs(
  local: WakuClient | null,
  tasks: readonly AgentSession[],
  remote: ReadonlyMap<string, RemotePaletteTask>,
  visible: ReadonlySet<string>,
) {
  const groups = new Map<
    string,
    { client: WakuClient; ids: Map<string, string>; projects: Set<string> }
  >()
  let offline = false
  for (const task of tasks) {
    const row = remote.get(task.id)
    const client = row ? row.client : local
    if (!client?.connected) {
      offline = true
      continue
    }
    if (!connections.has(client)) connections.set(client, ++sequence)
    const key = JSON.stringify([connections.get(client), row?.target.hostId, visible.has(task.id)])
    let group = groups.get(key)
    if (!group) {
      group = { client, ids: new Map(), projects: new Set() }
      groups.set(key, group)
    }
    group.projects.add(row?.target.projectId ?? task.project_id)
    group.ids.set(row?.target.sessionId ?? task.id, task.id)
  }
  // Keep debouncing stable across renders but invalidate replies on client replacement.
  const key = JSON.stringify([
    offline,
    ...Array.from(groups, ([id, job]) => [id, [...job.projects], ...job.ids]),
  ])
  return { key, offline, groups }
}

export async function searchPaletteMessages(
  jobs: ReturnType<typeof paletteSearchJobs>,
  query: string,
  parsed: SessionMessageSearchQuery,
  publish: (matches: SessionMessageMatch[]) => void,
) {
  let failed = jobs.offline
  await Promise.all(
    Array.from(jobs.groups.values(), async ({ client, ids, projects }) => {
      try {
        const response = await client.request({
          type: 'searchSessionMessages',
          query: parsed.projects.length ? scopeSessionSearchProjects(query, projects) : query,
          limit: Math.min(parsed.limit ?? 40, 200),
          scope: parsed.scope ?? 'active',
          sessionIds: [...ids.keys()],
        })
        if (response.type !== 'sessionMessageMatches' || !client.connected) {
          failed = true
          return
        }
        publish(
          response.matches.flatMap((match) => {
            const id = ids.get(match.session_id)
            return id ? [{ ...match, session_id: id }] : []
          }),
        )
      } catch {
        failed = true
      }
    }),
  )
  return failed
}
