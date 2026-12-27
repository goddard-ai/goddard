import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { ProjectOption } from './project-switch'

export type SwitchRow = { key: string; label: string; path?: string; option?: ProjectOption }
const actions: SwitchRow[] = [
  { key: 'chat', label: 'New chat' },
  { key: 'temporary', label: 'Temporary chat' },
]

export function recentProjectKeys(history: readonly string[], key: string) {
  return [key, ...history.filter((id) => id !== key)]
}

export function draftProjectChoices(
  options: ProjectOption[],
  history: readonly string[],
  current: string,
) {
  const all = options.map((option) => ({
    key: option.key,
    label: option.project.name,
    option,
    path: option.project.path.replace(/^\/(Users|home)\/[^/]+(?=\/|$)/, '~'),
  }))
  const byKey = new Map(all.map((row) => [row.key, row]))
  const recent: SwitchRow[] = []
  for (const key of [
    current,
    ...history,
    ...[...all]
      .sort((a, b) => b.option.project.created_at - a.option.project.created_at)
      .map((row) => row.key),
  ]) {
    const row = byKey.get(key)
    if (!row) continue
    byKey.delete(key)
    recent.push(row)
    if (recent.length === 10) break
  }
  return { all, initial: [...actions, ...recent], first: recent.length ? actions.length : 0 }
}

export type SwitchChoices = ReturnType<typeof draftProjectChoices>
export function searchDraftProjects(choices: SwitchChoices, query: string) {
  if (!query.trim()) return choices.initial
  const words = query.trim().toLowerCase().split(/\s+/)
  const matches = (text: string) => words.every((word) => text.toLowerCase().includes(word))
  const projects = choices.all
    .flatMap((row) => {
      const text = row.label + ' ' + row.path
      if (!matches(text)) return []
      return [{ row, score: words.reduce((n, word) => n + (fuzzyScore(word, text) ?? 0), 0) }]
    })
    .sort((a, b) => b.score - a.score)
    .slice(0, 50)
  return [...actions.filter((row) => matches(row.label)), ...projects.map((hit) => hit.row)]
}

export type ProjectCursor = { rows: SwitchRow[]; index: number; cycling: boolean; query: string }
export function projectCursor(choices: SwitchChoices): ProjectCursor {
  return { rows: choices.initial, index: choices.first, cycling: false, query: '' }
}
export function filterCursor(
  choices: SwitchChoices,
  cursor: ProjectCursor,
  query: string,
): ProjectCursor {
  const rows = searchDraftProjects(choices, query)
  const key = cursor.rows[cursor.index]?.key
  return {
    rows,
    query,
    cycling: false,
    index: query.trim()
      ? 0
      : Math.max(
          0,
          rows.findIndex((row) => row.key === key),
        ),
  }
}
export function advanceCursor(
  choices: SwitchChoices,
  cursor: ProjectCursor,
  reverse: boolean,
  chord: boolean,
) {
  const base = chord && !cursor.cycling ? projectCursor(choices) : cursor
  const length = base.rows.length
  if (!length) return base
  return {
    ...base,
    index: (base.index + (reverse ? -1 : 1) + length) % length,
    cycling: chord || base.cycling,
  }
}

// A projectless workspace belongs to one draft. Reusing one that already
// has a started task could expose that task's files to an unrelated chat.
export function reusableChat<T extends { id: string }>(
  drafts: readonly {
    id: string
    project_id: string
    incognito?: boolean
    side_chat_of?: string | null
    boss_managed?: boolean
  }[],
  projects: readonly T[],
  sessions: readonly { project_id: string }[],
  prepared: (id: string) => boolean,
) {
  const occupied = new Set(sessions.map((task) => task.project_id))
  const seen = new Set<string>()
  for (const draft of drafts) {
    if (seen.has(draft.project_id)) occupied.add(draft.project_id)
    seen.add(draft.project_id)
  }
  const available = new Map(
    projects.filter((project) => !occupied.has(project.id)).map((project) => [project.id, project]),
  )
  for (const draft of drafts) {
    if (draft.incognito || draft.side_chat_of || draft.boss_managed || prepared(draft.id)) continue
    const project = available.get(draft.project_id)
    if (project) return project
  }
}
