import { desktopText, type DesktopLocale } from './desktop-language'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { GithubProject } from './github-project-owner'
import type { FinderProject } from './finder-project-switcher'
import type { ProjectOption } from './project-switch'

export type SwitchRow = {
  key: string
  label: string
  path?: string
  option?: ProjectOption
  destination?: FinderProject
  page?: GithubProject
}
export function recentProjectKeys(history: readonly string[], key: string) {
  return [key, ...history.filter((id) => id !== key)]
}

export function draftProjectChoices(
  options: ProjectOption[],
  history: readonly string[],
  current: string,
  locale: DesktopLocale = 'en',
) {
  const actions: SwitchRow[] = [
    { key: 'chat', label: desktopText(locale, 'project.new_chat') },
    { key: 'temporary', label: desktopText(locale, 'project.temporary_chat') },
  ]
  const all = options.map((option) => ({
    key: option.key,
    label: option.label,
    option,
    path: displayPath(option.project.path),
    createdAt: option.project.created_at,
  }))
  return projectChoices(all, [current, ...history], actions)
}

function displayPath(path: string) {
  return path.replace(/^\/(Users|home)\/[^/]+(?=\/|$)/, '~')
}

export function destinationChoices(
  projects: readonly FinderProject[],
  history: readonly string[],
  purpose: 'terminal' | 'files',
) {
  const all = projects
    .filter(
      (project) =>
        !project.taskTarget &&
        (purpose === 'files' || project.owner.kind === 'local' || !!project.hostIdentity),
    )
    .map((destination) => ({
      key: JSON.stringify([
        destination.owner.kind === 'remote' ? destination.owner.hostId : null,
        destination.id,
      ]),
      label: destination.name,
      path: displayPath(destination.path),
      createdAt: destination.createdAt ?? 0,
      destination,
    }))
  return projectChoices(all, history, [])
}

export function releasesPageSwitch(event: Pick<KeyboardEvent, 'metaKey' | 'key'>) {
  return !event.metaKey && ['Meta', 'Shift', 'Control', 'Alt'].includes(event.key)
}

export function pageProjectChoices(
  projects: readonly GithubProject[],
  current: string,
  recent: Iterable<string>,
) {
  const rows = projects.map((page) => ({
    key: page.key,
    label: page.name || page.path,
    path: displayPath(page.path),
    createdAt: page.createdAt ?? 0,
    page,
  }))
  return projectChoices(rows, [current, ...recent], [])
}

function projectChoices(
  all: (SwitchRow & { createdAt: number })[],
  history: readonly string[],
  leading: SwitchRow[],
) {
  const byKey = new Map(all.map((row) => [row.key, row]))
  const recent: SwitchRow[] = []
  for (const key of [
    ...history,
    ...[...all].sort((a, b) => b.createdAt - a.createdAt).map((row) => row.key),
  ]) {
    const row = byKey.get(key)
    if (!row) continue
    byKey.delete(key)
    recent.push(row)
    if (recent.length === 10) break
  }
  return {
    all,
    leading,
    initial: [...leading, ...recent],
    first: recent.length ? leading.length : 0,
  }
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
  return [...choices.leading.filter((row) => matches(row.label)), ...projects.map((hit) => hit.row)]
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

// The menu is a snapshot. Never resolve a click against a replacement host
// that happens to publish the same project ID and path.
export function currentDestination(project: FinderProject, projects: readonly FinderProject[]) {
  const owner = project.owner
  return projects.some(
    (item) =>
      item.id === project.id &&
      item.path === project.path &&
      item.taskTarget === project.taskTarget &&
      (owner.kind === 'local'
        ? item.owner.kind === 'local'
        : item.owner.kind === 'remote' &&
          item.owner.hostId === owner.hostId &&
          !!project.hostIdentity &&
          project.hostIdentity === item.hostIdentity),
  )
}
