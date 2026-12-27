import type { Project, WakuClient } from '@waku/client'
import { terminalHome } from './terminal-home'

/** Register the daemon's resolved path, or reuse the existing project. */
export async function addProject(
  client: WakuClient,
  path: string,
  temporary = false,
  stillCurrent: () => boolean = () => true,
): Promise<Project> {
  const current = await client.request({ type: 'loadTaskState' })
  if (current.type !== 'taskState') throw new Error('Could not load projects.')
  if (!stillCurrent()) throw new Error('The selected checkout changed.')
  const existing = current.projects.find((project) => project.path === path)
  if (existing) return existing
  const project = newProject(path, temporary)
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

export function newProject(path: string, temporary = false): Project {
  const normalized = path.replace(/[\\/]+$/, '') || path
  const name = normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? 'Project'
  return {
    id: crypto.randomUUID(),
    name,
    path,
    created_at: Math.floor(Date.now() / 1000),
    temporary,
    starred: false,
    submissions_enabled: false,
  }
}

export async function discoverTaskDirectories(client: WakuClient, projectPaths: readonly string[]) {
  const home = await terminalHome(client)
  const parents = projectPaths.map((path) =>
    path.replace(/[\\/]+$/, '').match(/^(.+[\\/]|[\\/])[^\\/]+$/)?.[1],
  )
  const roots = Array.from(new Set([home, ...parents.filter((path) => path !== undefined)]))
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'searchDirectories', roots, max_depth: 4, cap: 5000 },
  })
  if (response.type !== 'workspace' || response.result.type !== 'directories')
    throw new Error('Could not discover folders for a new task.')
  return response.result.paths
}
