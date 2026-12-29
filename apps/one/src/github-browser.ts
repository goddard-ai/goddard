import type {
  GitHubAvailability,
  GitHubRepoRef,
  IssueSummary,
  PullRequestSummary,
  WakuClient,
  WorkItemQueryState,
  WorkspaceOperation,
} from '@waku/client'
import { proxy } from 'onyxia/valtio'

type Repository = { repo: GitHubRepoRef | null; availability: GitHubAvailability }
type BrowserState = {
  repository?: Repository
  query: WorkItemQueryState
  refreshing: boolean
  // Undefined means loading. Null means the host could not answer this list.
  pulls?: PullRequestSummary[] | null
  issues?: IssueSummary[] | null
}

async function read(client: WakuClient, operation: WorkspaceOperation) {
  try {
    const response = await client.request({ type: 'workspace', operation })
    if (response.type === 'workspace') return response.result
  } catch {
    // A missing list must not suppress a successful read of its sibling.
  }
}

export async function readRepositoryPulls(client: WakuClient, cwd: string, state: WorkItemQueryState) {
  const result = await read(client, { type: 'listRepoPullRequests', cwd, state, query: null })
  return result?.type === 'pullRequests' ? result.entries : null
}

async function readIssues(client: WakuClient, cwd: string, state: WorkItemQueryState) {
  const result = await read(client, { type: 'listIssues', cwd, state, query: null })
  return result?.type === 'issues' ? result.entries : null
}

async function resolveRepository(client: WakuClient, cwd: string): Promise<Repository> {
  const result = await read(client, { type: 'resolveGitHubRepo', cwd })
  return result?.type === 'gitHubRepo'
    ? { repo: result.repo, availability: result.availability }
    : { repo: null, availability: 'unavailable' }
}

// One instance per project and connection. The page invalidates pending reads
// when the owner changes or the experiment is switched off.
export function githubBrowser(client: WakuClient, cwd: string, query: WorkItemQueryState = 'open') {
  const state = proxy<BrowserState>({ query, refreshing: false })
  let generation = 0
  function cancel() {
    generation++
    state.refreshing = false
  }
  async function refresh(browsing = true) {
    if (!client.connected) return cancel()
    const version = ++generation
    const { query, repository } = state
    state.refreshing = true
    state.pulls ??= undefined
    state.issues ??= undefined
    const [resolved, pulls, issues] = await Promise.all([
      repository?.repo || repository?.availability === 'ready'
        ? repository
        : resolveRepository(client, cwd),
      browsing ? readRepositoryPulls(client, cwd, query) : undefined,
      browsing ? readIssues(client, cwd, query) : undefined,
    ])
    if (generation !== version) return
    state.refreshing = false
    if (!client.connected) return
    state.repository = resolved
    state.pulls = pulls
    state.issues = issues
  }
  function setQuery(query: WorkItemQueryState) {
    if (state.query === query) return
    state.query = query
    return refresh()
  }
  return { state, refresh, cancel, setQuery }
}

// Remember already loaded rows while a remote is offline. A replacement
// connection gets a new resolver and fresh lists, retaining only the filter.
export function projectBrowsers() {
  const entries = new Map<string, { client: WakuClient; browser: ReturnType<typeof githubBrowser> }>()
  return (scope: string, cwd: string, client: WakuClient | null, query?: WorkItemQueryState) => {
    const existing = entries.get(scope)
    if (!client || client === existing?.client) return existing?.browser
    const browser = githubBrowser(client, cwd, existing?.browser.state.query ?? query)
    entries.set(scope, { client, browser })
    return browser
  }
}

type FilterRow = {
  number: number
  title: string
  author?: string | null
  headBranch?: string | null
  labels?: readonly string[]
}

export function filterGithubRows<T extends FilterRow>(rows: readonly T[], filter: string) {
  const term = filter.trim().toLowerCase()
  if (!term) return rows
  const matches = (value?: string | null) => value?.toLowerCase().includes(term)
  return rows.filter(
    (row) =>
      matches(row.title) ||
      matches('#' + row.number) ||
      matches(row.author) ||
      matches(row.headBranch) ||
      row.labels?.some(matches),
  )
}

export function projectsTarget(
  projects: readonly { key: string }[],
  last: string | undefined,
  recent: Iterable<string>,
  selected?: string | null,
) {
  const available = new Set(projects.map((project) => project.key))
  return [last, ...recent, selected].find((id) => id && available.has(id)) ?? projects[0]?.key
}

export function repositoryHint(repository: Repository | undefined) {
  if (!repository) return 'github.loading'
  if (repository.repo) return null
  return (
    {
      missingCli: 'github.install_gh',
      unauthenticated: 'github.auth_gh',
      ready: 'github.not_a_repo',
      unavailable: 'github.unavailable',
    } as const
  )[repository.availability]
}

export function githubItemUrl(webUrl: string, kind: 'issue' | 'pullRequest', number: number) {
  if (!Number.isSafeInteger(number) || number < 1) return
  try {
    const url = new URL(webUrl)
    if (url.protocol !== 'https:' || url.username || url.password) return
    url.search = ''
    url.hash = ''
    url.pathname = url.pathname.replace(/\/$/, '') + (kind === 'issue' ? '/issues/' : '/pull/') + number
    return url.href
  } catch {
    return
  }
}
