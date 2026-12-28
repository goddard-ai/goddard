import type { AgentSession, Message, Project } from '@waku/client'

type Root = Pick<Project, 'id' | 'path'>
type Task = Pick<AgentSession, 'id' | 'project_id' | 'workspace'>
type Source = Pick<Message, 'turn_id' | 'sent_by_task' | 'report_trigger'>
type Destination = { directory: string } | { candidates: string[] }

export function codeTurnTasks(source: Source, messages: readonly Source[]) {
  const tasks = new Set<string>()
  if (source.sent_by_task) tasks.add(source.sent_by_task)
  if (source.turn_id)
    for (const row of messages) {
      if (row.turn_id !== source.turn_id) continue
      if (row.report_trigger?.employee) tasks.add(row.report_trigger.employee)
      if (row.sent_by_task) tasks.add(row.sent_by_task)
    }
  return [...tasks]
}

export function codePathTokens(text: string) {
  const tokens: string[] = []
  for (const match of text.matchAll(/[^\s"'`()<>{}\[\]|]+/gu)) {
    let token = match[0].replace(/^[,;]+|[,;]+$/g, '')
    while (token) {
      const colon = token.lastIndexOf(':')
      if (colon < 0 || !/^[0-9]+$/.test(token.slice(colon + 1))) break
      token = token.slice(0, colon)
    }
    if (token) tokens.push(token)
    if (tokens.length === 32) break
  }
  return tokens
}

export function codeRunDirectory(
  roots: readonly Root[],
  sessions: readonly Task[],
  taskIds: readonly string[],
  text: string,
  code: string,
  home: string | null,
  fallback: string | null,
  probe: (path: string, directory: boolean) => boolean,
): Destination {
  const referenced = new Map<string, string>()
  for (const id of taskIds) {
    const task = sessions.find((row) => row.id === id)
    if (!task || referenced.has(task.project_id)) continue
    const workspace = task.workspace
    const path =
      workspace?.kind === 'worktree'
        ? workspace.adoptedBy
          ? undefined
          : workspace.path
        : workspace?.kind === 'newWorktree'
          ? undefined
          : roots.find((row) => row.id === task.project_id)?.path
    if (path?.startsWith('/') && probe(path, true)) referenced.set(task.project_id, path)
  }
  if (referenced.size === 1) return { directory: [...referenced.values()][0]! }
  if (referenced.size > 1) return { candidates: [...referenced.keys()] }

  const projects = new Set<string>()
  for (const word of new Set([...codePathTokens(text), ...codePathTokens(code)])) {
    const token = word.startsWith('~/') && home ? home + word.slice(1) : word
    if (token.startsWith('/')) {
      let longest = -1
      const matches: string[] = []
      for (const root of roots) {
        const path = root.path.replace(/\/+$/, '')
        if (token !== path && !token.startsWith(path + '/')) continue
        if (path.length > longest) {
          longest = path.length
          matches.length = 0
        }
        if (path.length === longest) matches.push(root.id)
      }
      for (const id of matches) projects.add(id)
    } else {
      const relative = token.replace(/^\.\//, '')
      if (
        /^[/.~-]/.test(relative) ||
        relative.includes('://') ||
        !relative.includes('/') ||
        relative.split('/').includes('..')
      )
        continue
      for (const root of roots) if (probe(root.path + '/' + relative, false)) projects.add(root.id)
    }
  }
  if (projects.size > 1) return { candidates: [...projects] }
  const path = roots.find((root) => projects.has(root.id))?.path ?? fallback
  return path ? { directory: path } : { candidates: [] }
}

export function prioritizeCodeProjects<T extends { id: string }>(
  projects: readonly T[],
  candidates: readonly string[],
) {
  const rank = new Map(candidates.map((id, index) => [id, index]))
  return [...projects].sort(
    (a, b) => (rank.get(a.id) ?? candidates.length) - (rank.get(b.id) ?? candidates.length),
  )
}
