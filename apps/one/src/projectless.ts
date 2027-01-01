import type { Project, WakuClient } from '@waku/client'

/** Create the daemon-host workspace and register its project before starting a draft. */
export async function createProjectlessProject(
  client: WakuClient,
  current: () => boolean,
): Promise<Project | undefined> {
  // A workspace may already exist on the old host. Never continue its
  // registration or publish its result through a replacement connection.
  try {
    if (!current()) return
    const project = await registerProjectlessProject(client, current)
    if (current()) return project
  } catch (cause) {
    if (current()) throw cause
  }
}

async function registerProjectlessProject(client: WakuClient, active: () => boolean) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'createProjectlessWorkspace', prompt: null },
  })
  if (!active()) return
  if (response.type !== 'workspace' || response.result.type !== 'projectlessWorkspace')
    throw new Error('The daemon could not create a workspace.')
  const path = response.result.cwd
  const current = await client.request({ type: 'loadTaskState' })
  if (!active()) return
  if (current.type !== 'taskState')
    throw new Error(
      `The workspace was created at ${path}, but the task catalog could not be loaded.`,
    )
  const existing = current.projects.find((item) => item.path === path)
  if (existing) return existing
  const project: Project = {
    id: crypto.randomUUID(),
    name: 'No project',
    path,
    created_at: Math.floor(Date.now() / 1000),
    temporary: false,
    starred: false,
    submissions_enabled: false,
  }
  let failure = 'the daemon did not acknowledge it.'
  try {
    const saved = await client.request({
      type: 'saveTaskState',
      projects: [project],
      liveSessionIds: current.sessions.map((session) => session.id),
      sessions: [],
      sessionTails: [],
    })
    if (saved.type === 'taskStateSaved') return project
  } catch (cause) {
    failure = `could not confirm registration: ${cause instanceof Error ? cause.message : 'connection failed'}`
  }
  if (!active()) return
  // The daemon may have persisted the project before losing its reply.
  // A matching path alone could belong to another client's registration.
  const catalog = await client.request({ type: 'loadTaskState' }).catch(() => null)
  if (catalog?.type === 'taskState') {
    const confirmed = catalog.projects.find((row) => row.id === project.id && row.path === path)
    if (confirmed) return confirmed
  }
  throw new Error(`The workspace was created at ${path}, but ${failure}`)
}

export function isProjectlessPath(path: string, root: string | null | undefined) {
  if (!root) return false
  // Match waku-protocol's projectless::is_projectless_path, including workspaces
  // saved before the projects/ layout and the .waku to .goddard rename.
  const workspaces = normalize(root)
  const child = normalize(path)
  const under = (directory: string) => child === directory || child.startsWith(directory + '/')
  const legacy = (directory: string) =>
    child === directory ||
    (child.startsWith(directory + '/') &&
      /^\d{4}-\d{2}-\d{2}(?:\/|$)/.test(child.slice(directory.length + 1)))
  if (under(workspaces)) return true
  const parent = workspaces.lastIndexOf('/')
  if (parent === -1) return false
  const currentHome = workspaces.slice(0, parent)
  if (legacy(currentHome)) return true
  const home = currentHome.lastIndexOf('/')
  if (home === -1) return false
  const previousHome = currentHome.slice(0, home) + '/.waku'
  return under(previousHome + '/projects') || legacy(previousHome)
}

const normalize = (value: string) =>
  value
    .replace(/\\/g, '/')
    .replace(/\/+/g, '/')
    .replace(/\/\.(?=\/|$)/g, '')
    .replace(/\/$/, '')

export function restorableProjectlessPath(path: string, root: string | null | undefined) {
  if (!root || !isProjectlessPath(path, root)) return false
  const workspaces = normalize(root)
  return normalize(path) !== workspaces.slice(0, workspaces.lastIndexOf('/'))
}
