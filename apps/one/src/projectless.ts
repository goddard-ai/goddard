import type { Project, WakuClient } from '@waku/client'

/** Create the daemon-host workspace and register its project before starting a draft. */
export async function createProjectlessProject(client: WakuClient): Promise<Project> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'createProjectlessWorkspace', prompt: null },
  })
  if (response.type !== 'workspace' || response.result.type !== 'projectlessWorkspace')
    throw new Error('The daemon could not create a workspace.')
  const path = response.result.cwd
  const current = await client.request({ type: 'loadTaskState' })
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
  let saved
  try {
    saved = await client.request({
      type: 'saveTaskState',
      projects: [project],
      liveSessionIds: current.sessions.map((session) => session.id),
      sessions: [],
      sessionTails: [],
    })
  } catch (cause) {
    throw new Error(
      `The workspace was created at ${path}, but could not be registered: ${cause instanceof Error ? cause.message : 'connection failed'}`,
    )
  }
  if (saved.type !== 'taskStateSaved')
    throw new Error(`The workspace was created at ${path}, but the daemon did not acknowledge it.`)
  return project
}

export function isProjectlessPath(path: string, root: string | null | undefined) {
  if (!root) return false
  const normalize = (value: string) => value.replace(/\\/g, '/').replace(/\/+$/, '')
  const parent = normalize(root)
  const child = normalize(path)
  return child === parent || child.startsWith(`${parent}/`)
}
