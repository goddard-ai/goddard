import type { AgentSession, RepoWorktree } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { SyncProject } from './palette-sync'
import { existingWorktreeName, listExistingWorktrees } from './workspace-picker'
import { abbreviateHomePath } from './home-path'
import { providers } from './sidebar-model-detail'
import { sidebarAge } from './sidebar-age'
import { desktopText, type DesktopLocale } from './desktop-language'

export type SearchWorkspace =
  { kind: 'local' } | Extract<NonNullable<AgentSession['workspace']>, { kind: 'worktree' }>
export type SearchTarget = { projectId?: string; cwd?: string | null; hostId?: string }
export type WorktreePage = {
  project?: SyncProject
  entry?: RepoWorktree
  query: string
  cursor?: string
  archived?: boolean
}
type Action =
  | { kind: 'project'; project: SyncProject }
  | { kind: 'checkout'; entry: RepoWorktree }
  | { kind: 'task'; task: AgentSession }
  | { kind: 'create' | 'archive' | 'back' }
export type SearchChoice = { id: string; label: string; detail?: string } & Action

// The managed macOS daemon can return Git's /private/var or /private/tmp
// spelling for a checkout originally registered under /var or /tmp.
// Only compare aliases locally. Keep daemon paths intact on the wire.
function checkoutKey(project: SyncProject, path: string) {
  return project.daemon === 'local' && !project.remote
    ? path.replace(/^\/private(?=\/(?:var|tmp|etc)(?:\/|$))/, '')
    : path
}

export function initialWorktreePages(
  projects: SyncProject[],
  target: SearchTarget,
  tasks: AgentSession[],
  focused?: string | null,
): WorktreePage[] {
  let current = projects.find((p) => p.projectId === target.projectId)
  if (!current && target.cwd) {
    const owners = new Map(
      projects.filter((p) => p.remote?.hostId === target.hostId).map((p) => [p.projectId, p]),
    )
    const cwd = target.cwd
    current = projects.find(
      (p) => owners.has(p.projectId) && checkoutKey(p, p.cwd) === checkoutKey(p, cwd),
    )
    if (!current) {
      for (const task of tasks) {
        const owner = owners.get(task.project_id)
        if (owner && location(task, owner) === checkoutKey(owner, cwd)) {
          current = owner
          break
        }
      }
    }
  }
  const project = current || projects.find((p) => p.projectId === focused)
  return project
    ? [
        { query: '', cursor: project.id },
        { project, query: '' },
      ]
    : [{ query: '' }]
}

function location(task: AgentSession, project: SyncProject) {
  if (task.project_id !== project.projectId || task.boss_managed || task.side_chat_of) return
  if (task.workspace?.kind === 'newWorktree') return
  return checkoutKey(
    project,
    task.workspace?.kind === 'worktree' ? task.workspace.path : project.cwd,
  )
}

const statuses = {
  idle: 'command_palette.idle_task',
  connecting: 'daemon.phase_connecting',
  working: 'sidebar.status_working',
  waiting: 'sidebar.status_waiting',
  background: 'sidebar.status_background',
  failed: 'sidebar.status_failed',
} as const

export function worktreeChoices(
  page: WorktreePage,
  projects: SyncProject[],
  entries: RepoWorktree[],
  tasks: AgentSession[],
  current: string | null | undefined,
  home: string | null,
  locale: DesktopLocale,
  now: number,
) {
  const { project, entry, query } = page
  const age = (at: number) => sidebarAge(at * 1000, now, locale)
  const candidates: { choice: SearchChoice; score: number; recent: number; current: boolean }[] = []
  function add(choice: SearchChoice, keywords: string, recent: number, selected = false) {
    const score = fuzzyScore(query, choice.label + ' ' + keywords)
    if (score != null)
      candidates.push({ choice, score: entry ? 0 : score, recent, current: selected })
  }
  if (!project) {
    const latest = new Map<string, number>()
    for (const t of tasks)
      latest.set(t.project_id, Math.max(latest.get(t.project_id) ?? 0, t.updated_at))
    for (const p of projects) {
      add(
        {
          kind: 'project',
          project: p,
          id: p.id,
          label: p.name,
          detail: [abbreviateHomePath(p.cwd, p.remote ? null : home), p.host]
            .filter(Boolean)
            .join(' · '),
        },
        p.cwd,
        latest.get(p.projectId) ?? -1,
      )
    }
  } else if (!entry) {
    const activity = new Map<string, { count: number; at: number }>()
    for (const task of tasks) {
      const path = location(task, project)
      if (!path) continue
      const prior = activity.get(path)
      activity.set(path, {
        count: (prior?.count ?? 0) + 1,
        at: Math.max(prior?.at ?? 0, task.updated_at),
      })
    }
    for (const item of entries) {
      const path = checkoutKey(project, item.path)
      const stats = activity.get(path)
      const name = existingWorktreeName(item.path)
      const selected = !!current && checkoutKey(project, current) === path
      const detail = [
        item.branch ?? 'HEAD',
        abbreviateHomePath(item.path, project.remote ? null : home),
        desktopText(locale, 'command_palette.worktree_task_count', { count: stats?.count ?? 0 }),
        stats && age(stats.at),
        selected && desktopText(locale, 'command_palette.current'),
      ]
        .filter(Boolean)
        .join(' · ')
      add(
        {
          kind: 'checkout',
          entry: item,
          id: item.path,
          label: item.isMain
            ? name + ' · ' + desktopText(locale, 'command_palette.main_checkout')
            : name,
          detail,
        },
        [item.branch, item.path].join(' '),
        stats?.at ?? -1,
        selected,
      )
    }
  } else {
    for (const task of tasks) {
      if (
        location(task, project) !== checkoutKey(project, entry.path) ||
        (!page.archived && task.archived_at != null)
      )
        continue
      const label =
        task.title.trim() && task.title !== 'New task'
          ? task.title
          : task.auto_title?.trim() || 'New Task'
      const detail = [
        providers[task.provider]?.name ?? task.provider,
        desktopText(locale, statuses[task.status]),
        age(task.updated_at),
        task.archived_at != null && desktopText(locale, 'command_palette.archived_task'),
      ]
        .filter(Boolean)
        .join(' · ')
      add({ kind: 'task', task, id: task.id, label, detail }, '', task.updated_at)
    }
  }
  const rows = candidates
    .sort(
      (a, b) =>
        b.score - a.score ||
        Number(b.current) - Number(a.current) ||
        b.recent - a.recent ||
        (!entry ? a.choice.label.localeCompare(b.choice.label) : 0) ||
        a.choice.id.localeCompare(b.choice.id),
    )
    .map((item) => item.choice)
  if (entry) {
    rows.unshift({
      kind: 'create',
      id: 'create',
      label: desktopText(locale, 'command_palette.new_task_in_worktree'),
    })
    rows.push({
      kind: 'archive',
      id: 'archive',
      label: desktopText(
        locale,
        page.archived
          ? 'command_palette.hide_archived_tasks'
          : 'command_palette.show_archived_tasks',
      ),
    })
  } else if (project)
    rows.push({
      kind: 'back',
      id: 'back',
      label: desktopText(locale, 'command_palette.worktree_change_project'),
    })
  return rows
}

export async function checkedSearchWorkspace(
  project: SyncProject,
  entry: RepoWorktree,
): Promise<SearchWorkspace> {
  if (!project.current()) throw new Error('The project changed. Reopen the picker.')
  const entries = await listExistingWorktrees(project.client, project.cwd)
  if (
    !project.current() ||
    !entries.some(
      (row) =>
        row.path === entry.path &&
        row.isMain === entry.isMain &&
        (row.branch ?? null) === (entry.branch ?? null),
    )
  )
    throw new Error('The worktree changed. Select it again.')
  if (checkoutKey(project, entry.path) === checkoutKey(project, project.cwd))
    return { kind: 'local' }
  // A pre-existing checkout must survive automatic cleanup of the new task.
  return {
    kind: 'worktree',
    path: entry.path,
    name: existingWorktreeName(entry.path),
    branch: entry.branch ?? null,
    baseBranch: null,
    borrowed: true,
  }
}
