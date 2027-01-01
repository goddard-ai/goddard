import { taskEnvironment } from '@waku/client'
import type { ProjectName } from './project-display-names'
import type { AgentSession, Project, WakuClient, WorkspaceMove } from '@waku/client'
import { retireWorkspace } from './workspace-use'
import { invalidateTaskWorkspace } from './workspace-invalidation'
import { isProjectlessPath } from './projectless'

type MenuProject = Pick<
  Project,
  'id' | 'path' | 'kind' | 'temporary' | 'name' | 'starred' | 'created_at'
>
export type ProjectSource = {
  client: WakuClient
  host?: { id: string; identity: object; name: string }
  projects: readonly MenuProject[]
  projectName?: ProjectName
  sessions: readonly Pick<AgentSession, 'project_id' | 'created_at'>[]
  projectlessRoot?: string | null
  current: () => boolean
  refresh: () => void
}
export type ProjectOption = {
  source: ProjectSource
  project: MenuProject
  label: string
  recent: number
  key: string
}

export function projectOptions(
  sources: ProjectSource[],
  client: WakuClient,
  projectId: string,
  draft: boolean,
) {
  const rows: ProjectOption[] = []
  for (const source of sources) {
    if (!draft && source.client !== client) continue
    const last = new Map<string, number>()
    for (const task of source.sessions)
      last.set(task.project_id, Math.max(task.created_at, last.get(task.project_id) ?? 0))
    for (const project of source.projects) {
      if (
        project.kind === 'friends' ||
        project.temporary ||
        isProjectlessPath(project.path, source.projectlessRoot)
      )
        continue
      rows.push({
        project,
        label: source.projectName?.(project.id, source.host?.id) ?? project.name,
        source,
        recent: last.get(project.id) ?? project.created_at,
        key: JSON.stringify([source.host?.id ?? null, project.id]),
      })
    }
  }
  const selected = (item: ProjectOption) =>
    !item.project.starred && item.source.client === client && item.project.id === projectId
  return rows.sort(
    (a, b) =>
      Number(b.project.starred) - Number(a.project.starred) ||
      Number(selected(b)) - Number(selected(a)) ||
      b.recent - a.recent ||
      a.label.toLowerCase().localeCompare(b.label.toLowerCase()),
  )
}
export function filterProjects(rows: ProjectOption[], search: string) {
  const tokens = search.trim().toLowerCase().split(/\s+/)
  return rows.filter(({ project, label }) => {
    const haystack = (
      label +
      ' ' +
      project.path.replace(/^\/(Users|home)\/[^/]+(?=\/|$)/, '~')
    ).toLowerCase()
    return tokens.every((token) => haystack.includes(token))
  })
}
export async function starProject({ source, project }: ProjectOption) {
  const state = await source.client.request({ type: 'loadTaskState' })
  const found =
    state.type === 'taskState' &&
    state.projects.find((row) => row.id === project.id && row.path === project.path)
  if (state.type !== 'taskState' || !found || !source.current())
    throw new Error('The project changed. Reopen the picker.')
  const starred = !found.starred
  const saved = await source.client.request({
    type: 'saveTaskState',
    projects: [{ ...found, starred }],
    sessions: [],
    sessionTails: [],
    liveSessionIds: state.sessions.map((row) => row.id),
  })
  if (saved.type !== 'taskStateSaved') throw new Error('Could not save the project star.')
  if (source.current()) source.refresh()
  return starred
}
export function canSwitchProject(task: AgentSession) {
  return (
    !task.boss_managed &&
    !task.side_chat_of &&
    !task.friend_peer_id &&
    !task.planning &&
    task.archived_at == null &&
    taskEnvironment(task) === 'local' &&
    !(task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
  )
}

export function moveNotice(move: WorkspaceMove) {
  const { from, to } = move
  if (move.projectSwitch)
    return `The user moved this session to a different project — your working directory is now ${to}. Treat it as the project root: read and write files only under it.${move.crossRepo ? ' The new root belongs to a different repository than the old one.' : ''} The checkout it ran in before, ${from}, still exists but is now a stale copy — absolute paths recorded earlier in this conversation point there.`
  return `The working directory for this session moved to ${to}. The checkout it ran in before, ${from}, still exists but is now a stale copy — absolute paths recorded earlier in this conversation point there. Read and write files only under the new directory.`
}
function root(task: AgentSession, projects: readonly MenuProject[]) {
  return task.workspace?.kind === 'worktree'
    ? task.workspace.path
    : projects.find((row) => row.id === task.project_id)?.path
}
export async function crossRepository(client: WakuClient, from: string, to: string) {
  async function common(cwd: string) {
    try {
      const result = await client.request({
        type: 'workspace',
        operation: { type: 'gitCommonDir', cwd },
      })
      if (result.type === 'workspace' && result.result.type === 'gitCommonDir')
        return result.result.dir
    } catch {
      /* Unknown repository identity requires explicit confirmation. */
    }
  }
  const [left, right] = await Promise.all([common(from), common(to)])
  return !left || left !== right
}
export async function switchTaskProject(
  client: WakuClient,
  task: AgentSession,
  option: ProjectOption,
  confirmed: boolean,
  current: () => boolean,
) {
  const { source, project } = option
  const from = root(task, source.projects)
  const active = () => client.connected && source.current() && current()
  if (
    !from ||
    source.client !== client ||
    task.project_id === project.id ||
    !canSwitchProject(task) ||
    !active()
  )
    throw new Error('The task or project is no longer available.')
  const crossRepo = await crossRepository(client, from, project.path)
  if (!active()) throw new Error('The selected task changed.')
  if (crossRepo && !confirmed) return 'confirm'
  const reserved = await retireWorkspace([task.id], async () => {
    const catalog = await client.request({ type: 'loadTaskState' })
    if (
      catalog.type !== 'taskState' ||
      !catalog.projects.some(
        (p) =>
          p.id === project.id &&
          p.path === project.path &&
          !p.temporary &&
          p.kind !== 'friends' &&
          !isProjectlessPath(p.path, catalog.projectlessRoot),
      )
    )
      throw new Error('The target project changed.')
    const attached = await client.request({ type: 'attachSession' }, task.id)
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    const latest = result.type === 'session' ? result.session : null
    if (
      !active() ||
      attached.type !== 'sessionRuntime' ||
      !latest ||
      latest.id !== task.id ||
      !canSwitchProject(latest) ||
      latest.project_id !== task.project_id ||
      root(latest, catalog.projects) !== from ||
      latest.metadata_revision !== task.metadata_revision ||
      !!latest.incognito !== !!task.incognito ||
      latest.detail_loaded === false
    )
      throw new Error('The task or checkout changed. Reopen the project picker.')
    const move = { from, to: project.path, projectSwitch: true, crossRepo }
    const turn = latest.turns.at(-1)
    const running = turn?.status === 'running'
    const now = Math.floor(Date.now() / 1000)
    const noticeId = crypto.randomUUID()
    const noticeText = 'Moved to ' + option.label
    const next: AgentSession = {
      ...latest,
      project_id: project.id,
      workspace: { kind: 'local' },
      workspace_moved_from: null,
      workspace_move: move,
      updated_at: Math.max(now, latest.updated_at),
      messages: [
        ...latest.messages,
        {
          id: noticeId,
          role: 'system',
          turn_id: running ? turn.id : null,
          content: noticeText,
          notice: { type: 'status', kind: 'projectSwitched' },
          created_at: now,
          streaming: false,
        },
      ],
    }
    let failure: unknown
    const saved = await client
      .request({
        type: 'saveTaskState',
        projects: [],
        sessions: [next],
        sessionTails: [],
        liveSessionIds: [task.id],
      })
      .catch((cause) => {
        failure = cause
        return null
      })
    const matches = (row: AgentSession | null | undefined) =>
      row?.id === task.id &&
      row.project_id === project.id &&
      row.workspace?.kind !== 'worktree' &&
      row.workspace_move?.to === project.path &&
      row.workspace_move.from === from &&
      row.workspace_move.projectSwitch
    const acknowledged = saved?.type === 'taskStateSaved' && saved.sessions.some(matches)
    const ownsConnection = () => client.connected && source.current()
    let notifyRuntime = !!attached.runtimeId
    if (!acknowledged) {
      // Never replay a move. Filtered and stable sessions use the daemon's
      // apply_project_switch, which generates its own notice ID and advances
      // metadata_revision exactly once without changing history_generation.
      const reply = ownsConnection()
        ? await client.request({ type: 'hydrateSession', sessionId: task.id }).catch(() => null)
        : null
      const row = reply?.type === 'session' ? reply.session : null
      const lastMove = row?.messages.findLast(
        ({ notice }) => notice?.type === 'status' && notice.kind === 'projectSwitched',
      )
      const projected =
        row &&
        lastMove &&
        row.metadata_revision === (latest.metadata_revision ?? 0) + 1 &&
        !latest.messages.some((message) => message.id === lastMove.id)
      if (
        !row ||
        !matches(row) ||
        !lastMove ||
        (row.history_generation ?? 0) !== (latest.history_generation ?? 0) ||
        !!row.workspace_move?.crossRepo !== crossRepo ||
        lastMove.role !== 'system' ||
        lastMove.content !== noticeText ||
        (lastMove.id !== noticeId && !projected)
      ) {
        invalidateTaskWorkspace(client, task.id)
        if (ownsConnection()) source.refresh()
        throw (
          failure ??
          new Error(
            'The daemon did not confirm the project move. Refresh the task before retrying.',
          )
        )
      }
      const last = row.turns.at(-1)
      notifyRuntime =
        notifyRuntime &&
        last?.id === turn?.id &&
        last?.status === turn?.status &&
        row.status === latest.status
      if (notifyRuntime && ownsConnection()) {
        const runtime = await client.request({ type: 'attachSession' }, task.id).catch(() => null)
        notifyRuntime =
          runtime?.type === 'sessionRuntime' &&
          runtime.runtimeId === attached.runtimeId &&
          (!running || !!runtime.supportsSteer)
      }
    }
    if (notifyRuntime && attached.runtimeId && ownsConnection()) {
      if (running && attached.supportsSteer) {
        await client
          .request(
            { type: 'steer', prompt: moveNotice(move), hidden: true },
            task.id,
            attached.runtimeId,
          )
          .catch(() => {})
      } else if (!running && ['idle', 'failed'].includes(latest.status)) {
        await client.request({ type: 'closeSession' }, task.id, attached.runtimeId).catch(() => {})
      }
    }
  })
  if (!reserved) throw new Error('Another operation is using this workspace.')
  invalidateTaskWorkspace(client, task.id)
  if (source.current()) source.refresh()
  return 'moved'
}
