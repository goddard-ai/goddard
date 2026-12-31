import type { AgentSession, Project } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import {
  sessionMessageSearchIsBlank,
  type SessionMessageSearchQuery,
} from '@waku/client/session-search'
import type { ProjectName } from './project-display-names'
import type { RemotePaletteTask } from './remote-palette'
import { sidebarTaskVisible } from './sidebar-tasks'

export function paletteTaskAllowed(
  task: AgentSession,
  parsed: SessionMessageSearchQuery,
  projectIds: ReadonlySet<string>,
  focusedProject: string | null,
) {
  return (
    sidebarTaskVisible({ ...task, archived_at: null }) &&
    (parsed.scope === 'any' ||
      (parsed.scope === 'archived' ? task.archived_at != null : task.archived_at == null)) &&
    !task.boss_managed &&
    (!focusedProject || task.project_id === focusedProject) &&
    (!parsed.projects.length || projectIds.has(task.project_id)) &&
    (!parsed.statuses.length || parsed.statuses.includes(task.status))
  )
}

export function paletteFiltersOnly(parsed: SessionMessageSearchQuery) {
  return !parsed.text.trim() && !sessionMessageSearchIsBlank(parsed)
}

export function paletteTaskTitle(task: Pick<AgentSession, 'title' | 'auto_title'>) {
  return task.title.trim() && task.title !== 'New task'
    ? task.title
    : task.auto_title?.trim() || 'New Task'
}

export function paletteTaskMatch(
  query: string,
  task: AgentSession,
  project?: Project,
  remote?: RemotePaletteTask,
  projectName?: ProjectName,
  titleOnly = false,
) {
  const label = paletteTaskTitle(task)
  const workspace = task.workspace
  const checkout = workspace?.kind === 'worktree' ? workspace : null
  const name = workspace?.kind === 'newWorktree' ? workspace.baseBranch : checkout?.name
  const folder =
    remote?.projectLabel ?? remote?.project ?? projectName?.(task.project_id) ?? project?.name
  const detail = [remote?.detail ?? folder, name && '#' + name].filter(Boolean).join(' · ')
  if (!query.trim() || titleOnly) return { label, detail, rank: fuzzyScore(query, label) }
  const rank = fuzzyScore(
    query,
    [
      label,
      folder,
      remote?.projectPath ?? project?.path,
      checkout?.path,
      name,
      checkout?.branch,
      task.provider,
      task.model,
      'task session chat conversation',
    ]
      .filter(Boolean)
      .join(' '),
  )
  return { label, detail, rank }
}

export function literalPaletteMatch(needle: string, label: string) {
  const text = label.trim().toLowerCase()
  return (
    !!needle &&
    (text === needle ||
      ([...needle].filter((character) => !/\s/.test(character)).length >= 3 &&
        text.includes(needle)))
  )
}

export type CommandSection = 'custom' | 'prompts' | 'settings'

type RankedEntry = {
  section?: CommandSection
  id: string
  label: string
  rank: number
  recency: number
  exact?: boolean
  inSidebar?: boolean
  content?: boolean
  relevance?: number
}

export function orderPaletteResults<T extends RankedEntry>(
  entries: T[],
  needle: string,
  limit?: number,
  selectedId?: string | null,
) {
  if (!needle && !entries.some((item) => item.id.startsWith('task:'))) return entries.slice(0, 60)
  const commands: T[] = []
  const tasks: T[] = []
  for (const entry of entries) {
    if (entry.id.startsWith('task:')) tasks.push(entry)
    else commands.push(entry)
  }
  commands.sort((a, b) => b.rank - a.rank || b.recency - a.recency)
  tasks.sort(
    (a, b) =>
      Number(!!b.content) - Number(!!a.content) ||
      Number(!!b.exact) - Number(!!a.exact) ||
      Number(!!b.inSidebar) - Number(!!a.inSidebar) ||
      (b.relevance ?? 0) - (a.relevance ?? 0) ||
      (a.exact && b.exact ? 0 : b.rank - a.rank) ||
      b.recency - a.recency,
  )
  // A transcript hit upgrades the existing task row, preserving keyboard selection.
  const seen = new Set<string>()
  const unique = tasks.filter((task) => {
    if (seen.has(task.id)) return false
    seen.add(task.id)
    return true
  })
  const visible = unique.slice(0, Math.min(limit ?? 12, 12))
  if (selectedId && visible[0]?.content && !visible.some((task) => task.id === selectedId)) {
    const selected = unique.find((task) => task.id === selectedId)
    if (selected) visible[visible.length - 1] = selected
  }

  const promote = commands.some(
    (item) => item.id.startsWith('custom-command-') && literalPaletteMatch(needle, item.label),
  )
  const best: T[] = []
  const groups: Record<CommandSection | 'commands' | 'tasks', T[]> = {
    commands: [],
    custom: [],
    prompts: [],
    tasks: visible,
    settings: [],
  }
  for (const item of commands) {
    if (promote && literalPaletteMatch(needle, item.label)) best.push(item)
    else groups[item.section ?? 'commands'].push(item)
  }
  const exact = (item: T) => Number(item.label.trim().toLowerCase() === needle)
  best.sort((a, b) => exact(b) - exact(a))
  // Sections stay together. Only the strongest score in each section
  // determines its position, with desktop query order breaking ties.
  const sections = Object.values(groups)
    .filter((rows) => rows.length)
    .map((rows) => ({ rows, score: rows.reduce((max, row) => Math.max(max, row.rank), 0) }))
    .sort((a, b) => b.score - a.score)
  // Keep the task section and the selected command inside One's row cap.
  const selectedCommand = commands.find((row) => row.id === selectedId)
  let available = 60 - visible.length - (selectedCommand ? 1 : 0)
  const ranked: T[] = []
  for (const rows of [best, ...sections.map((section) => section.rows)]) {
    if (rows === visible) {
      ranked.push(...visible)
      continue
    }
    for (const row of rows) {
      if (row === selectedCommand) ranked.push(row)
      else if (available > 0) {
        ranked.push(row)
        available--
      }
    }
  }
  if (!selectedId || !ranked.some((row) => row.id === selectedId)) return ranked

  // Rust inserts arriving transcript matches directly below the selection.
  // Keep the selected row in place even if it now has its own snippet.
  const otherHits = ranked.filter((row) => row.content && row.id !== selectedId)
  if (!otherHits.length) return ranked
  const results = ranked.filter((row) => !row.content || row.id === selectedId)
  results.splice(results.findIndex((row) => row.id === selectedId) + 1, 0, ...otherHits)
  return results
}
