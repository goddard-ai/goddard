import { readRepositoryPulls } from './github-browser'
import type { PullRequestSummary, WakuClient } from '@waku/client'

// This is the Projects browser preference, independent of sidebar PR badges.
export function githubBrowserEnabled(
  settings: { github_browser_enabled?: unknown; github_enabled?: unknown },
  development: boolean,
) {
  const flag = settings.github_browser_enabled
  if (typeof flag === 'boolean') return flag
  return typeof settings.github_enabled === 'boolean' ? settings.github_enabled : development
}

function isPullLink(entry: PullRequestSummary) {
  if (!Number.isSafeInteger(entry.number) || entry.number < 1) return false
  try {
    const url = new URL(entry.url)
    return (
      url.protocol === 'https:' &&
      !url.username &&
      !url.password &&
      url.pathname.replace(/\/$/, '').endsWith('/pull/' + entry.number)
    )
  } catch {
    return false
  }
}

export async function branchPullRequests(client: WakuClient, cwd: string, enabled: boolean) {
  const pulls = new Map<string, PullRequestSummary>()
  if (!enabled || !client.connected) return pulls
  const entries = await readRepositoryPulls(client, cwd, 'open')
  for (const entry of entries ?? []) {
    if (entry.headBranch && isPullLink(entry)) pulls.set(entry.headBranch, entry)
  }
  return pulls
}
