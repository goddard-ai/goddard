import type { IssueSummary, PullRequestSummary, WakuClient } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'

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
  if (repo?.type !== 'gitHubRepo' || !repo.repo) return { items: [], availability }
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
  return { items: ranked.slice(0, 64).map(({ item }) => item), availability }
}

/** Only known, whitespace-delimited references expand; the display text stays untouched. */
export function expandComposerWorkItems(
  prompt: string,
  known: ReadonlyMap<number, ComposerWorkItem>,
) {
  return prompt.replace(
    /(^|\s)#(\d+)(?![\p{L}\p{N}])/gu,
    (token, boundary: string, digits: string) => {
      const number = Number(digits)
      const item = Number.isSafeInteger(number) ? known.get(number) : undefined
      if (!item) return token
      const noun = item.kind === 'issue' ? 'GitHub issue' : 'GitHub pull request'
      return `${boundary}${noun} #${item.number} "${item.title}" (${item.url})`
    },
  )
}
