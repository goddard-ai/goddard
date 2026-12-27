import type { AgentSession, IssueSummary, PullRequestSummary, WakuClient } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { proxy } from 'onyxia/valtio'

export type ComposerWorkItem = {
  kind: 'issue' | 'pullRequest'
  number: number
  title: string
  url: string
  state: 'open' | 'closed' | 'notPlanned' | 'draft' | 'merged'
  author?: string | null
  updatedAt?: number | null
}

function issueItem(issue: IssueSummary): ComposerWorkItem {
  return {
    kind: 'issue',
    number: issue.number,
    title: issue.title,
    url: issue.url,
    state:
      issue.state === 'closed' && issue.stateReason === 'notPlanned' ? 'notPlanned' : issue.state,
    author: issue.author,
    updatedAt: issue.updatedAt,
  }
}

function pullItem(pr: PullRequestSummary): ComposerWorkItem {
  return {
    kind: 'pullRequest',
    number: pr.number,
    title: pr.title,
    url: pr.url,
    state: pr.state === 'open' && pr.isDraft ? 'draft' : pr.state,
    author: pr.author,
    updatedAt: pr.updatedAt,
  }
}

/** Read from the workspace's own daemon, including direct lookups for number searches. */
export async function searchComposerWorkItems(
  client: WakuClient,
  cwd: string,
  query: string,
  active: () => boolean,
) {
  if (!active()) return null
  async function request(operation: Parameters<WakuClient['request']>[0] & { type: 'workspace' }) {
    try {
      const response = await client.request(operation)
      return response.type === 'workspace' ? response.result : null
    } catch {
      return null
    }
  }
  const search = query.trim() || null
  const [repo, issues, pulls] = await Promise.all([
    request({
      type: 'workspace',
      operation: { type: 'resolveGitHubRepo', cwd },
    }),
    request({
      type: 'workspace',
      operation: { type: 'listIssues', cwd, state: 'all', query: search },
    }),
    request({
      type: 'workspace',
      operation: {
        type: 'listRepoPullRequests',
        cwd,
        state: 'all',
        query: search,
      },
    }),
  ])
  if (!active()) return null
  const availability = repo?.type === 'gitHubRepo' ? repo.availability : 'unavailable'
  if (repo?.type !== 'gitHubRepo' || !repo.repo)
    return { items: [], known: [], availability, hasRepo: false }
  const listed = [
    ...(issues?.type === 'issues' ? (issues.entries ?? []) : []).map(issueItem),
    ...(pulls?.type === 'pullRequests' ? (pulls.entries ?? []) : []).map(pullItem),
  ]
  const numeric = /^\d+$/.test(query.trim()) ? Number(query.trim()) : NaN
  const exact: ComposerWorkItem[] = []
  if (Number.isSafeInteger(numeric) && !listed.some((item) => item.number === numeric)) {
    const [issue, pull] = await Promise.all([
      request({
        type: 'workspace',
        operation: { type: 'getIssue', cwd, number: numeric },
      }),
      request({
        type: 'workspace',
        operation: { type: 'getPullRequest', cwd, number: numeric },
      }),
    ])
    if (!active()) return null
    if (issue?.type === 'issue' && issue.detail) exact.push(issueItem(issue.detail.summary))
    if (pull?.type === 'pullRequest' && pull.detail) exact.push(pullItem(pull.detail.summary))
  }
  listed.sort((a, b) => (b.updatedAt ?? -Infinity) - (a.updatedAt ?? -Infinity))
  const seen = new Set<number>()
  const items = [...exact, ...listed].filter((item) => {
    if (seen.has(item.number)) return false
    seen.add(item.number)
    return true
  })
  const ranked = items.flatMap((item, index) => {
    const score = fuzzyScore(query, `#${item.number} ${item.title}`)
    return score === null ? [] : [{ item, score, index }]
  })
  ranked.sort((a, b) => b.score - a.score || a.index - b.index)
  return {
    items: ranked.slice(0, 64).map(({ item }) => item),
    known: items,
    availability,
    hasRepo: true,
  }
}

let workspaces = new WeakMap<WakuClient, Map<string, Map<number, ComposerWorkItem>>>()
export const composerWorkItemRevision = proxy({ value: 0, enabled: false })

export function setGithubReferences(enabled: boolean) {
  composerWorkItemRevision.enabled = enabled
  if (!enabled) {
    workspaces = new WeakMap()
    composerWorkItemRevision.value++
  }
}

export function rememberComposerWorkItems(
  client: WakuClient,
  cwd: string,
  items: readonly ComposerWorkItem[],
) {
  if (!items.length) return
  let paths = workspaces.get(client)
  if (!paths) workspaces.set(client, (paths = new Map()))
  let known = paths.get(cwd)
  if (!known) paths.set(cwd, (known = new Map()))
  for (const item of items) known.set(item.number, item)
  composerWorkItemRevision.value++
}

export function expandKnownComposerWorkItems(client: WakuClient, cwd: string, prompt: string) {
  const known = workspaces.get(client)?.get(cwd)
  return known ? expandComposerWorkItems(prompt, known) : prompt
}

/** Resolve a task's current workspace on its own daemon; never borrow another host's cache. */
export async function expandKnownTaskWorkItems(
  client: WakuClient,
  task: AgentSession,
  prompt: string,
) {
  if (!prompt.includes('#') || !workspaces.get(client)?.size) return prompt
  if (task.workspace?.kind === 'worktree')
    return expandKnownComposerWorkItems(client, task.workspace.path, prompt)
  if (task.workspace?.kind === 'newWorktree') return prompt
  const state = await client.request({ type: 'loadTaskState' })
  if (state.type !== 'taskState')
    throw new Error('Could not check the task workspace. The follow-up remains queued.')
  const latest = state.sessions.find((item) => item.id === task.id)
  if (
    !latest ||
    latest.project_id !== task.project_id ||
    latest.archived_at != null ||
    JSON.stringify(latest.workspace ?? null) !== JSON.stringify(task.workspace ?? null)
  )
    throw new Error('The task workspace changed. The follow-up remains queued.')
  const project = state.projects.find((item) => item.id === task.project_id)
  if (!project) throw new Error('The task project is unavailable. The follow-up remains queued.')
  return expandKnownComposerWorkItems(client, project.path, prompt)
}

/** A newly created worktree belongs to the same repository as its planned base. */
export function copyComposerWorkItems(client: WakuClient, from: string, to: string) {
  if (from === to) return
  const source = workspaces.get(client)?.get(from)
  if (source) rememberComposerWorkItems(client, to, [...source.values()])
}

/** Match the desktop's first-use order and never invent details for unknown numbers. */
export function knownComposerWorkItems(
  client: WakuClient | null,
  cwd: string | null | undefined,
  text: string,
) {
  const known = client && cwd ? workspaces.get(client)?.get(cwd) : undefined
  if (!known || !text.includes('#')) return []
  const items: ComposerWorkItem[] = []
  const seen = new Set<number>()
  let rest = text
  for (let index = rest.indexOf('#'); index !== -1; index = rest.indexOf('#')) {
    const previous = Array.from(rest.slice(0, index)).at(-1)
    const digits = /^\d*/.exec(rest.slice(index + 1))![0]
    const next = Array.from(rest.slice(index + 1 + digits.length))[0]
    const number = Number(digits)
    if (
      (!previous || /\s/u.test(previous)) &&
      digits.length &&
      (!next || !/[\p{Alphabetic}\p{Number}]/u.test(next)) &&
      Number.isSafeInteger(number) &&
      !seen.has(number)
    ) {
      seen.add(number)
      const item = known.get(number)
      if (item) items.push(item)
    }
    rest = rest.slice(index + 1 + digits.length)
  }
  return items
}

export function workItemMentionTrigger(text: string, cursor: number) {
  const end = Math.max(0, Math.min(cursor, text.length))
  const before = text.slice(0, end)
  const lineStart = before.lastIndexOf('\n') + 1
  if (text[lineStart] === '/') return null
  const whitespace = /\s(?=\S*$)/u.exec(before)
  const start = whitespace ? whitespace.index + whitespace[0].length : 0
  return text[start] === '#' && end > start
    ? { start, end, query: text.slice(start + 1, end) }
    : null
}

export function insertWorkItemMention(
  text: string,
  trigger: NonNullable<ReturnType<typeof workItemMentionTrigger>>,
  number: number,
) {
  const prefix = `${text.slice(0, trigger.start)}#${number} `
  return { text: prefix + text.slice(trigger.end), cursor: prefix.length }
}

/** Only known, whitespace-delimited references expand; the display text stays untouched. */
export function expandComposerWorkItems(
  prompt: string,
  known: ReadonlyMap<number, ComposerWorkItem>,
) {
  let rest = prompt
  let expanded = ''
  for (let index = rest.indexOf('#'); index !== -1; index = rest.indexOf('#')) {
    const previous = Array.from(rest.slice(0, index)).at(-1)
    const digits = /^\d*/.exec(rest.slice(index + 1))![0]
    const next = Array.from(rest.slice(index + 1 + digits.length))[0]
    const number = Number(digits)
    const item =
      (!previous || /\s/u.test(previous)) &&
      digits.length > 0 &&
      (!next || !/[\p{Alphabetic}\p{Number}]/u.test(next)) &&
      Number.isSafeInteger(number)
        ? known.get(number)
        : undefined
    if (item) {
      const noun = item.kind === 'issue' ? 'GitHub issue' : 'GitHub pull request'
      expanded += `${rest.slice(0, index)}${noun} #${item.number} "${item.title}" (${item.url})`
    } else expanded += rest.slice(0, index + 1 + digits.length)
    rest = rest.slice(index + 1 + digits.length)
  }
  return expanded + rest
}
