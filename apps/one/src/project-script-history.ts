import type { AgentSession } from '@waku/client'
import type { FinderProject } from './finder-project-switcher'
import type { ProjectScript } from './project-scripts'

type Recent = { project_id: string; key: string }
const storageKey = (scope: string) =>
  'goddard.one.recent-project-scripts.v1:' + encodeURIComponent(scope)
const scriptKey = (script: ProjectScript) => [script.source, script.name, script.command].join('\0')

export function readScriptHistory(
  storage: Pick<Storage, 'getItem'>,
  scope: string,
  legacy?: unknown,
): Recent[] {
  const raw = storage.getItem(storageKey(scope))
  const items: unknown =
    raw !== null
      ? JSON.parse(raw)
      : legacy &&
          typeof legacy === 'object' &&
          'app_state_version' in legacy &&
          legacy.app_state_version === 1 &&
          'recent_project_scripts' in legacy
        ? legacy.recent_project_scripts
        : []
  if (!Array.isArray(items)) return []
  return items
    .filter(
      (item): item is Recent =>
        typeof item?.project_id === 'string' &&
        typeof item.key === 'string' &&
        /^(package\.json|just|Makefile)\0[^\0]+\0[^\0]+$/.test(item.key),
    )
    .slice(0, 128)
    .map(({ project_id, key }) => ({ project_id, key }))
}

export function rememberScript(
  storage: Pick<Storage, 'setItem'>,
  scope: string,
  history: Recent[],
  projectId: string,
  script: ProjectScript,
) {
  const key = scriptKey(script)
  const next = [
    { project_id: projectId, key },
    ...history.filter((row) => row.project_id !== projectId || row.key !== key),
  ].slice(0, 128)
  storage.setItem(storageKey(scope), JSON.stringify(next))
  return next
}

export function orderScripts(items: ProjectScript[], history: Recent[], projectId: string) {
  const keys = history.filter((row) => row.project_id === projectId).map((row) => row.key)
  const rank = (script: ProjectScript) => {
    const i = keys.indexOf(scriptKey(script))
    return i < 0 ? keys.length : i
  }
  return [...items].sort((a, b) => rank(a) - rank(b))
}

export function orderScriptProjects(
  projects: FinderProject[],
  selected: string | undefined,
  sessions: readonly AgentSession[],
  recent: string[],
) {
  const byTask = new Map(sessions.map((task) => [task.id, task.project_id]))
  const order = new Set([selected, ...recent.map((id) => byTask.get(id))])
  const rank = new Map(Array.from(order, (id, i) => [id, i]))
  return projects
    .filter((p) => p.owner.kind === 'local')
    .sort(
      (a, b) =>
        (rank.get(a.id) ?? rank.size) - (rank.get(b.id) ?? rank.size) ||
        (b.createdAt ?? 0) - (a.createdAt ?? 0),
    )
}
