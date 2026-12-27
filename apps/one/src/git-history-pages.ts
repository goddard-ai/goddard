import type { CommitEntry, WakuClient } from '@waku/client'

export const pageSize = 100

export function nearHistoryEnd(content: number, viewport: number, offset: number) {
  return viewport > 0 && content - viewport - offset <= 160
}

type Page = { skip: number; limit: number }

export async function readHistoryPage(
  client: WakuClient,
  cwd: string,
  searchBase: boolean,
  base: string | null,
  page: Page,
) {
  const response = await client.request({
    type: 'workspace',
    operation: searchBase
      ? { type: 'listBaseCommits', cwd, base, ...page }
      : { type: 'listCommits', cwd, ...page },
  })
  if (response.type !== 'workspace' || response.result.type !== 'commits')
    throw new Error('Could not load Git history.')
  return response.result.entries
}

export type HistoryPages = {
  entries: CommitEntry[]
  pending: Page | null
  failed: { page: Page; message: string } | null
  hasMore: boolean
}

export function refreshHistory(entries: CommitEntry[] = []): HistoryPages {
  return {
    entries,
    pending: { skip: 0, limit: Math.max(pageSize, entries.length) },
    failed: null,
    hasMore: false,
  }
}

export function nextHistoryPage(history: HistoryPages): HistoryPages {
  if (!history.hasMore || history.pending || history.failed) return history
  return { ...history, pending: { skip: history.entries.length, limit: pageSize } }
}

export function retryHistory(history: HistoryPages): HistoryPages {
  if (!history.failed) return history
  return { ...history, pending: { ...history.failed.page }, failed: null }
}

// The request identity distinguishes equal offsets after a refresh or retry.
export function finishHistoryPage(
  history: HistoryPages,
  page: Page,
  result: CommitEntry[] | Error,
): HistoryPages {
  if (history.pending !== page) return history
  if (result instanceof Error) {
    return { ...history, pending: null, failed: { page, message: result.message } }
  }
  const entries = page.skip ? history.entries.slice() : []
  const seen = new Set(entries.map((entry) => entry.sha))
  const previousLength = entries.length
  for (const entry of result) {
    if (seen.has(entry.sha)) continue
    entries.push(entry)
    seen.add(entry.sha)
  }
  // A moving ref can overlap pages. Do not continuously request a full page
  // of duplicates when the viewport is still at the end.
  return {
    entries,
    pending: null,
    failed: null,
    hasMore: result.length === page.limit && entries.length > previousLength,
  }
}
