import type { AgentSession, Project, WakuClient } from '@waku/client'
import { isProjectlessPath } from './projectless'
import { retireWorkspace } from './workspace-use'

export type ProjectFiles = {
  directory(path: string): boolean
  bookmark(path: string): number[] | undefined
  resolve(bookmark: number[]): string | undefined
}

function parts(path: string) {
  if (!path.startsWith('/')) return null
  const components = path.split('/').filter(Boolean)
  return components.includes('..') || components.includes('.') ? null : components
}

export function remapWorktree(oldPath: string, newPath: string, stored: string) {
  const old = parts(oldPath)
  const next = parts(newPath)
  const worktree = parts(stored)
  if (!old || !next || !worktree) return null
  let shared = 0
  while (shared < old.length && old[shared] === worktree[shared]) shared++
  const suffix = old.length - shared - 1
  if (
    suffix < 0 ||
    next.length <= suffix ||
    worktree[shared] !== 'worktrees' ||
    worktree.length < shared + 4 + suffix
  )
    return null
  const moved = [...next.slice(0, next.length - suffix - 1), ...worktree.slice(shared)]
  return {
    path: '/' + moved.join('/'),
    root: '/' + moved.slice(0, moved.length - suffix).join('/'),
    previousRoot: '/' + worktree.slice(0, worktree.length - suffix).join('/'),
  }
}

export function inspectProjectFolder(project: Project, files: ProjectFiles) {
  if (files.directory(project.path)) {
    const bookmark = project.bookmark?.length ? undefined : files.bookmark(project.path)
    return bookmark ? { kind: 'bookmark' as const, bookmark } : { kind: 'present' as const }
  }
  const path = project.bookmark?.length ? files.resolve(project.bookmark) : undefined
  if (!path || !files.directory(path)) return { kind: 'missing' as const }
  return path === project.path ? { kind: 'present' as const } : { kind: 'moved' as const, path }
}

export class ProjectPathInUse extends Error {
  constructor(readonly project: Project) {
    super('That folder is already registered.')
  }
}

export async function relocateProject(
  client: WakuClient,
  expected: Project,
  path: string,
  files: ProjectFiles,
  current: () => boolean,
) {
  const check = () => {
    if (!current() || !client.connected) throw new Error('The project connection changed.')
  }
  async function catalog() {
    check()
    const result = await client.request({ type: 'loadTaskState' })
    check()
    if (result.type !== 'taskState') throw new Error('Could not load project locations.')
    return result
  }
  const state = await catalog()
  const project = state.projects.find((row) => row.id === expected.id)
  if (
    !project ||
    project.path !== expected.path ||
    isProjectlessPath(project.path, state.projectlessRoot) ||
    !parts(path) ||
    !files.directory(path)
  )
    throw new Error('The project folder changed.')
  const conflict = state.projects.find((row) => row.id !== project.id && row.path === path)
  if (conflict) throw new ProjectPathInUse(conflict)
  if (path === project.path) return
  const tasks = state.sessions.filter((row) => row.project_id === project.id)
  const reserved = await retireWorkspace(
    tasks.map((row) => row.id),
    async () => {
      const roots = new Set<string>()
      const moved: AgentSession[] = []
      for (const row of tasks) {
        if (row.workspace?.kind !== 'worktree') continue
        const stored = row.workspace.path
        const mapped = remapWorktree(project.path, path, stored)
        if (!mapped) continue
        if (files.directory(stored)) {
          roots.add(mapped.previousRoot)
          continue
        }
        roots.add(mapped.root)
        if (mapped.path === stored) continue
        // The daemon deliberately ignores workspace changes on catalog rows.
        check()
        const reply = await client.request({ type: 'hydrateSession', sessionId: row.id })
        const task = reply.type === 'session' ? reply.session : null
        if (
          !task ||
          task.id !== row.id ||
          task.project_id !== project.id ||
          task.detail_loaded === false ||
          task.workspace?.kind !== 'worktree' ||
          task.workspace.path !== stored ||
          task.boss_managed ||
          (task.status !== 'idle' && task.status !== 'failed')
        )
          throw new Error('A worktree is busy or changed. Check the task before relocating.')
        moved.push({ ...task, workspace: { ...task.workspace, path: mapped.path } })
      }
      const validate = (latest: typeof state) => {
        const original = latest.projects.find((item) => item.id === project.id)
        if (
          !original ||
          original.path !== project.path ||
          latest.projects.some((item) => item.id !== project.id && item.path === path) ||
          !files.directory(path)
        )
          throw new Error('The project folder changed.')
        const rows = new Map(latest.sessions.map((row) => [row.id, row]))
        const siblings = latest.sessions.filter((row) => row.project_id === project.id)
        if (
          siblings.length !== tasks.length ||
          tasks.some((previous) => {
            const row = rows.get(previous.id)
            return (
              row?.project_id !== project.id ||
              JSON.stringify(row.workspace) !== JSON.stringify(previous.workspace)
            )
          })
        )
          throw new Error('Project worktrees changed during relocation.')
        for (const task of moved) {
          const row = rows.get(task.id)
          if (
            !row ||
            row.project_id !== project.id ||
            row.workspace?.kind !== 'worktree' ||
            row.status !== task.status ||
            row.metadata_revision !== task.metadata_revision ||
            row.history_generation !== task.history_generation ||
            row.updated_at !== task.updated_at ||
            files.directory(row.workspace.path) ||
            task.workspace?.kind !== 'worktree' ||
            remapWorktree(project.path, path, row.workspace.path)?.path !== task.workspace.path
          )
            throw new Error('A worktree changed during relocation.')
        }
        return { original, rows }
      }

      // A Git repository may own sibling worktrees even if none of its
      // tasks have a managed checkout in the current catalog.
      let repair = roots.size > 0
      if (!repair) {
        check()
        const identity = await client.request({
          type: 'workspace',
          operation: { type: 'inspectBranchMetadata', cwd: path, identity_only: true },
        })
        if (identity.type !== 'workspace' || identity.result.type !== 'branchMetadata')
          throw new Error('Could not check the new project folder.')
        repair = !!identity.result.snapshot?.repository
      }

      // Keep the old location discoverable until repair is acknowledged.
      // Git repair can safely repeat after a lost reply or failed save.
      check()
      if (repair) {
        validate(await catalog())
        const repaired = await client.request({
          type: 'workspace',
          operation: { type: 'repairWorktrees', cwd: path, paths: [...roots] },
        })
        if (repaired.type !== 'workspace' || repaired.result.type !== 'ack')
          throw new Error('Could not confirm Git worktree repair.')
      }
      const { original, rows } = validate(await catalog())
      const updated = {
        ...original,
        path,
        name: parts(path)?.at(-1) ?? 'Project',
        bookmark: files.bookmark(path) ?? null,
      }
      check()
      const saved = await client.request({
        type: 'saveTaskState',
        projects: [updated],
        sessions: moved,
        sessionTails: [],
        liveSessionIds: [...rows.keys()],
      })
      if (saved.type !== 'taskStateSaved')
        throw new Error('Could not save the new project location.')
      const confirmed = await catalog()
      const workspaces = new Map(confirmed.sessions.map((row) => [row.id, row.workspace]))
      if (
        !confirmed.projects.some((item) => item.id === project.id && item.path === path) ||
        moved.some((task) => {
          const workspace = workspaces.get(task.id)
          return (
            workspace?.kind !== 'worktree' ||
            task.workspace?.kind !== 'worktree' ||
            workspace.path !== task.workspace.path
          )
        })
      )
        throw new Error('Check the saved project and worktree locations before continuing.')
    },
  )
  if (!reserved) throw new Error('A task is using the project workspace.')
}

export async function scanProjectFolders(
  client: WakuClient,
  files: ProjectFiles,
  current: () => boolean,
  observe: (project: Project, missing: boolean) => void,
  moved: (project: Project, path: string) => void,
  failed: (cause: unknown) => void,
) {
  const state = await client.request({ type: 'loadTaskState' })
  if (!current() || state.type !== 'taskState') return
  const backfill = new Map<string, { path: string; bookmark: number[] }>()
  for (const project of state.projects) {
    if (!current()) return
    if (isProjectlessPath(project.path, state.projectlessRoot)) continue
    // Yield between native filesystem probes on large catalogs.
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
    if (!current()) return
    try {
      const result = inspectProjectFolder(project, files)
      if (result.kind === 'bookmark')
        backfill.set(project.id, { path: project.path, bookmark: result.bookmark })
      if (result.kind === 'moved') {
        await relocateProject(
          client,
          project,
          result.path,
          files,
          () => current() && !files.directory(project.path),
        )
        if (!current()) return
        moved(project, result.path)
      }
      observe(project, result.kind === 'missing')
    } catch (cause) {
      if (!current()) return
      const missing = !files.directory(project.path)
      observe(project, missing)
      if (missing) failed(cause)
    }
  }
  if (!backfill.size || !current()) return
  const latest = await client.request({ type: 'loadTaskState' })
  if (!current() || latest.type !== 'taskState') return
  const projects = latest.projects.flatMap((project) => {
    const item = backfill.get(project.id)
    return item && item.path === project.path && !project.bookmark?.length
      ? [{ ...project, bookmark: item.bookmark }]
      : []
  })
  if (!projects.length) return
  const saved = await client.request({
    type: 'saveTaskState',
    projects,
    sessions: [],
    sessionTails: [],
    liveSessionIds: latest.sessions.map((row) => row.id),
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not save Finder bookmarks.')
}
