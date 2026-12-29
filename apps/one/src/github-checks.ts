import type { PullRequestCheck } from '@waku/client'

export function checkDuration(seconds: number) {
  if (seconds >= 3600) return Math.floor(seconds / 3600) + 'h ' + Math.floor((seconds % 3600) / 60) + 'm'
  if (seconds >= 60) return Math.floor(seconds / 60) + 'm ' + (seconds % 60) + 's'
  return seconds + 's'
}

export function checkDestination(check: Pick<PullRequestCheck, 'runId' | 'url'>, activity: boolean) {
  if (activity && check.runId != null && Number.isSafeInteger(check.runId) && check.runId > 0)
    return { run: check.runId }
  if (!check.url) return
  try {
    const url = new URL(check.url)
    if (url.protocol === 'https:' && !url.username && !url.password) return { url: check.url }
  } catch {
    // Unusable check URLs still have a status to display.
  }
}
