import type { GitHubRelease, GitHubWorkflowRun, WakuClient, WorkspaceOperation } from '@waku/client'
import { proxy } from 'onyxia/valtio'

type Selection = { tag: string } | { run: number }
type State = {
  releases?: GitHubRelease[] | null
  runs?: GitHubWorkflowRun[] | null
  selected?: Selection
  detail?: GitHubRelease | GitHubWorkflowRun | null
  detailVersion: number
}

type Schedule = (callback: () => void, delay: number) => () => void
const schedulePoll: Schedule = (callback, delay) => {
  const timer = setTimeout(callback, delay)
  return () => clearTimeout(timer)
}

export function githubActivity(cwd: string, schedule: Schedule = schedulePoll) {
  const state = proxy<State>({ detailVersion: 0 })
  let client: WakuClient | null = null
  let current = () => false
  let listVersion = 0
  let cancelPoll: (() => void) | undefined
  function active() {
    return !!client?.connected && current()
  }
  async function read(operation: WorkspaceOperation) {
    try {
      const response = await client?.request({ type: 'workspace', operation })
      if (response?.type === 'workspace') return response.result
    } catch {
      // A transport or CLI error is distinct from an empty result.
    }
  }
  async function select(target: Selection) {
    if (!active()) return
    state.selected = target
    state.detail = undefined
    const version = ++state.detailVersion
    const result = await read(
      'tag' in target
        ? { type: 'getGitHubRelease', cwd, tag: target.tag }
        : { type: 'getGitHubWorkflowRun', cwd, run_id: target.run },
    )
    if (!active() || version !== state.detailVersion) return
    if ('tag' in target) {
      state.detail =
        result?.type === 'gitHubRelease' && result.detail?.tagName === target.tag ? result.detail : null
    } else {
      state.detail =
        result?.type === 'gitHubWorkflowRun' && result.detail?.databaseId === target.run
          ? result.detail
          : null
    }
  }
  async function refresh(poll = false) {
    if (!active()) return
    cancelPoll?.()
    const version = ++listVersion
    state.releases ??= undefined
    state.runs ??= undefined
    const selected = state.selected
    const list = read({ type: 'listGitHubActivity', cwd })
    if (selected && (!poll || 'run' in selected)) void select(selected)
    const result = await list
    if (!active() || version !== listVersion) return
    const activity = result?.type === 'gitHubActivity' ? result : null
    state.releases = activity?.releases ?? null
    state.runs = activity?.runs ?? null
    if (activity?.runs?.some((run) => run.status !== 'completed')) {
      cancelPoll = schedule(() => {
        if (version === listVersion) void refresh(true)
      }, 20_000)
    }
  }
  function stop() {
    cancelPoll?.()
    cancelPoll = undefined
    listVersion++
    state.detailVersion++
    client = null
  }
  function start(connection: WakuClient, valid: () => boolean) {
    stop()
    client = connection
    current = valid
    void refresh()
    return stop
  }
  return { state, start, select, refresh }
}

export function activityRows<
  T extends
    | Pick<GitHubRelease, 'tagName' | 'name'>
    | Pick<GitHubWorkflowRun, 'name' | 'displayTitle' | 'headBranch'>,
>(rows: readonly T[], filter: string) {
  const term = filter.toLowerCase()
  if (!term) return rows
  const matches = (text: string | null) => text?.toLowerCase().includes(term)
  return rows.filter(
    (entry) =>
      matches(entry.name) ||
      ('tagName' in entry
        ? matches(entry.tagName)
        : matches(entry.displayTitle) || matches(entry.headBranch)),
  )
}

export function activityLines(text: string, kind: 'release' | 'log') {
  const lines = text ? text.split(/\r?\n/) : []
  if (lines.at(-1) === '') lines.pop()
  const limit = kind === 'release' ? 200 : 500
  return {
    lines: kind === 'release' ? lines.slice(0, limit) : lines.slice(-limit),
    truncated: lines.length > limit,
  }
}

export function runAppearance(run: Pick<GitHubWorkflowRun, 'conclusion' | 'status'>) {
  const status = run.conclusion || run.status
  const tone = ['failure', 'timed_out', 'action_required'].includes(status)
    ? 'failure'
    : status === 'success'
      ? 'success'
      : ['in_progress', 'queued', 'requested', 'waiting'].includes(status)
        ? 'active'
        : ['cancelled', 'completed', 'skipped', 'neutral'].includes(status)
          ? 'muted'
          : 'default'
  return { status, tone } as const
}

export function activityEnabled(
  settings: { github_activity_enabled?: unknown; github_enabled?: unknown },
  development: boolean,
) {
  const flag = settings.github_activity_enabled
  return typeof flag === 'boolean'
    ? flag
    : typeof settings.github_enabled === 'boolean'
      ? settings.github_enabled
      : development
}
