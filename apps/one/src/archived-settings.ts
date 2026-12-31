import type { AgentSession, SessionMessageMatch, WakuClient } from '@waku/client'
import { paletteTaskTitle } from './palette-task-search'
import type { ProjectName } from './project-display-names'

export type ArchiveSource = {
  client: WakuClient
  hostId?: string
  name?: string
  tasks: readonly AgentSession[]
  current(): boolean
  selected(): string | null
}

export type RestoredTask = Pick<ArchiveSource, 'hostId' | 'client'> & {
  taskId: string
  projectId: string
}

// A toast can outlive its connection or another archive of the same task.
export function restoredTask(sources: ArchiveSource[], target: RestoredTask) {
  const source = sources.find(row => row.hostId === target.hostId && row.client === target.client)
  if (!source?.current()) return
  return source.tasks.find(task =>
    task.id === target.taskId && task.project_id === target.projectId && task.archived_at == null,
  )
}

export function archivedCatalog(sources: ArchiveSource[], projectName: ProjectName) {
  const projects = new Map<string, string>()
  const rows = sources.flatMap((source) =>
    source.tasks.flatMap((task) => {
      if (task.archived_at == null || task.boss_managed || task.friend_peer_id || task.side_chat_of)
        return []
      const key = JSON.stringify([source.hostId, task.id])
      const project = JSON.stringify([source.hostId, task.project_id])
      const label = projectName(task.project_id, source.hostId) ?? task.project_id
      const name = source.name ? label + ' · ' + source.name : label
      projects.set(project, name)
      return [
        {
          key,
          source,
          task,
          project,
          name,
          title: paletteTaskTitle(task),
          archived: task.archived_at,
        },
      ]
    }),
  )
  rows.sort((a, b) => b.archived - a.archived)
  return {
    rows,
    projects: new Map(
      [...projects].sort((a, b) => a[1].toLowerCase().localeCompare(b[1].toLowerCase())),
    ),
  }
}

export type ArchivedRow = ReturnType<typeof archivedCatalog>['rows'][number]
export type ArchiveHits = Map<string, SessionMessageMatch>

export function filterArchive(rows: ArchivedRow[], query: string, hits?: ArchiveHits) {
  return rows.filter(
    (row) =>
      !query ||
      row.title.toLowerCase().includes(query) ||
      row.name.toLowerCase().includes(query) ||
      hits?.has(row.key),
  )
}

export async function searchArchive(rows: ArchivedRow[], query: string) {
  const groups = new Map<ArchiveSource, Map<string, string>>()
  for (const row of rows) {
    let ids = groups.get(row.source)
    if (!ids) groups.set(row.source, (ids = new Map()))
    ids.set(row.task.id, row.key)
  }
  const hits: ArchiveHits = new Map()
  let failed = false
  await Promise.all(
    [...groups].map(async ([source, ids]) => {
      if (!source.current()) return
      try {
        const result = await source.client.request({
          type: 'searchSessionMessages',
          scope: 'archived',
          query,
          limit: 50,
          sessionIds: [...ids.keys()],
        })
        if (!source.current()) return
        if (result.type !== 'sessionMessageMatches') {
          failed = true
          return
        }
        for (const match of result.matches) {
          const key = ids.get(match.session_id)
          if (key && !hits.has(key)) hits.set(key, match)
        }
      } catch {
        if (source.current()) failed = true
      }
    }),
  )
  return { hits, failed }
}
