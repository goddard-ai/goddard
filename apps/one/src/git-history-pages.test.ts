import { expect, test } from 'bun:test'
import type { CommitEntry } from '@waku/client'
import {
  finishHistoryPage,
  nearHistoryEnd,
  nextHistoryPage,
  refreshHistory,
  retryHistory,
} from './git-history-pages'

function commits(start: number, count = 100): CommitEntry[] {
  return Array.from({ length: count }, (_, index) => ({
    sha: String(start + index),
    short_sha: '',
    subject: '',
    body: '',
    author: '',
    author_email: '',
    authored_at: 0,
    additions: 0,
    deletions: 0,
  }))
}

function firstPage() {
  const initial = refreshHistory()
  return finishHistoryPage(initial, initial.pending!, commits(0))
}

test('history follows the desktop 160px threshold including an underfilled viewport', () => {
  expect(nearHistoryEnd(2600, 440, 1999)).toBe(false)
  expect(nearHistoryEnd(2600, 440, 2000)).toBe(true)
  expect(nearHistoryEnd(80, 440, 0)).toBe(true)
  expect(nearHistoryEnd(0, 0, 0)).toBe(false)
})

test('paging is single flight and stops at a short page', () => {
  const loading = nextHistoryPage(firstPage())
  expect(loading.pending).toEqual({ skip: 100, limit: 100 })
  expect(nextHistoryPage(loading)).toBe(loading)
  const complete = finishHistoryPage(loading, loading.pending!, commits(100, 7))
  expect(complete.entries).toHaveLength(107)
  expect(nextHistoryPage(complete)).toBe(complete)
})

test('refresh retains the loaded window and rejects old replies even for equal offsets', () => {
  const loading = nextHistoryPage(firstPage())
  const second = finishHistoryPage(loading, loading.pending!, commits(100))
  const refreshing = refreshHistory(second.entries)
  expect(refreshing.entries).toBe(second.entries)
  expect(refreshing.pending).toEqual({ skip: 0, limit: 200 })
  const newer = refreshHistory(second.entries)
  expect(finishHistoryPage(newer, refreshing.pending!, commits(1, 200))).toBe(newer)
  const refreshed = finishHistoryPage(newer, newer.pending!, commits(-1, 200))
  expect(refreshed.entries).toEqual(commits(-1, 200))
  expect(nextHistoryPage(refreshed).pending?.skip).toBe(200)
  expect(refreshHistory().entries).toHaveLength(0)
})

test('failed page preserves visible rows and retries only that range', () => {
  const loading = nextHistoryPage(firstPage())
  const failure = finishHistoryPage(loading, loading.pending!, new Error('offline'))
  expect(failure.entries).toBe(loading.entries)
  expect(nextHistoryPage(failure)).toBe(failure)
  expect(failure.failed?.message).toBe('offline')
  const retry = retryHistory(failure)
  expect(retry.pending).toEqual(loading.pending)
  expect(finishHistoryPage(retry, loading.pending!, commits(100))).toBe(retry)
  expect(finishHistoryPage(retry, retry.pending!, commits(100))).toMatchObject({
    failed: null,
    hasMore: true,
  })
})

test('overlap advances by unique commits and a duplicate-only page stops the loop', () => {
  const page = nextHistoryPage(firstPage())
  const overlap = finishHistoryPage(page, page.pending!, commits(99))
  expect(overlap.entries).toEqual(commits(0, 199))
  const next = nextHistoryPage(overlap)
  expect(next.pending?.skip).toBe(199)
  const exhausted = finishHistoryPage(next, next.pending!, commits(99))
  expect(exhausted.hasMore).toBe(false)
})
