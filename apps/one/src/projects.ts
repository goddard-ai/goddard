import type { Project, WakuClient } from '@waku/client'
import { terminalHome } from './terminal-home'

export type ProjectFolder = { path: string; bookmark?: number[] }
export type ProjectPickerMode = 'project' | 'task' | 'incognito'

/** A native sheet can remain open across navigation or a daemon restart. */
export async function pickProjectFolder(
  client: WakuClient,
  mode: ProjectPickerMode,
  choose: () => Promise<ProjectFolder | null>,
  current: () => boolean,
) {
  let interrupted = false
  const stop = client.subscribeConnectionState((state) => {
    if (state !== 'connected') interrupted = true
  })
  const active = () => !interrupted && client.connected && current()
  try {
    if (!active()) return null
    const folder = await choose()
    if (!folder || !active()) return null
    const project = await addProject(
      client,
      folder.path,
      mode !== 'project',
      active,
      folder.bookmark,
    )
    return active() ? project : null
  } catch (cause) {
    if (!active()) return null
    throw cause
  } finally {
    stop()
  }
}

/** Register the daemon's resolved path, or reuse the existing project. */
export async function addProject(
  client: WakuClient,
  path: string,
  temporary = false,
  stillCurrent: () => boolean = () => true,
  bookmark?: number[],
): Promise<Project> {
  const current = await client.request({ type: 'loadTaskState' })
  if (current.type !== 'taskState') throw new Error('Could not load projects.')
  if (!stillCurrent()) throw new Error('The selected checkout changed.')
  const existing = current.projects.find((project) => project.path === path)
  if (existing) return existing
  const project = newProject(path, temporary)
  if (bookmark?.length) project.bookmark = bookmark
  return saveNewProject(client, project, current.sessions, stillCurrent)
}

// Only for new registrations. An existing project's ID and path cannot
// confirm a metadata edit, a move, or any other update.
export async function saveNewProject(
  client: WakuClient,
  project: Project,
  sessions: readonly { id: string }[],
  current: () => boolean,
): Promise<Project> {
  let failure: unknown
  let saved
  try {
    saved = await client.request({
      type: 'saveTaskState',
      projects: [project],
      liveSessionIds: sessions.map((session) => session.id),
      sessions: [],
      sessionTails: [],
    })
  } catch (cause) {
    failure = cause
  }
  if (!current()) throw new Error('The selected checkout changed.')
  if (saved?.type === 'taskStateSaved') return project
  // A lost reply can follow a successful write. Read once without replaying
  // the save or adopting another client's registration of the same folder.
  const catalog = await client.request({ type: 'loadTaskState' }).catch(() => null)
  if (!current()) throw new Error('The selected checkout changed.')
  if (catalog?.type === 'taskState') {
    const confirmed = catalog.projects.find(
      (row) => row.id === project.id && row.path === project.path,
    )
    if (confirmed) return confirmed
  }
  throw failure ?? new Error('The daemon did not acknowledge the project.')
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
  const parents = projectPaths.map(
    (path) => path.replace(/[\\/]+$/, '').match(/^(.+[\\/]|[\\/])[^\\/]+$/)?.[1],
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
