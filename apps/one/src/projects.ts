import type { Project, WakuClient } from '@waku/client'

/** Register the daemon's resolved path, or reuse the existing project. */
export async function addProject(client: WakuClient, path: string): Promise<Project> {
  const current = await client.request({ type: 'loadTaskState' })
  if (current.type !== 'taskState') throw new Error('Could not load projects.')
  const existing = current.projects.find((project) => project.path === path)
  if (existing) return existing
  const normalized = path.replace(/[\\/]+$/, '') || path
  const name = normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? 'Project'
  const project: Project = {
    id: crypto.randomUUID(),
    name,
    path,
    created_at: Math.floor(Date.now() / 1000),
    temporary: false,
    starred: false,
    submissions_enabled: false,
  }
  const saved = await client.request({
    type: 'saveTaskState',
    projects: [project],
    liveSessionIds: current.sessions.map((session) => session.id),
    sessions: [],
    sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved')
    throw new Error('The daemon did not acknowledge the project.')
  return project
}
