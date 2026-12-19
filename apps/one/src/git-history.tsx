import type { CommitSearchScope, UpstreamStatus, WakuClient } from '@waku/client'
import { useEffect, useRef, useState, type RefObject } from 'react'
import { ReviewFiles } from './review-files'
import { GitHistoryRow, type CommitLane } from './git-history-row'
import { readCommitReview, splitReviewPatch, type ReviewFile } from './workspace-review-data'
import styles from './git-panel.style'

type WorkspaceResult = Extract<
  Awaited<ReturnType<WakuClient['request']>>,
  { type: 'workspace' }
>['result']
type Commit = Extract<WorkspaceResult, { type: 'commits' }>['entries'][number]
const pageSize = 100

export function GitHistory({
  client,
  cwd,
  revision,
  searchRef,
  baseBranch,
  searchBase,
  branch,
  upstream,
  mergeBase,
}: {
  client: WakuClient
  cwd: string
  revision: number
  searchRef: RefObject<HTMLInputElement | null>
  baseBranch: string | null
  searchBase: boolean
  branch: string
  upstream: UpstreamStatus | null
  mergeBase: string | null
}) {
  const historySource = JSON.stringify([cwd, revision, searchBase, baseBranch])
  const historyGeneration = useRef({ source: historySource, value: 0 })
  if (historyGeneration.current.source !== historySource) {
    historyGeneration.current = {
      source: historySource,
      value: historyGeneration.current.value + 1,
    }
  }
  const historyKey = JSON.stringify([historySource, historyGeneration.current.value])
  const [historyPage, setHistoryPage] = useState({ key: '', page: 1 })
  const [historyRetry, setHistoryRetry] = useState(0)
  const pages = historyPage.key === historyKey ? historyPage.page : 1
  const [history, setHistory] = useState<{
    key: string
    entries: Commit[]
    hasMore: boolean
    loading: boolean
    error: string | null
  } | null>(null)
  const currentHistory = history?.key === historyKey ? history : null
  const [upstreamExpanded, setUpstreamExpanded] = useState(false)
  const upstreamKey = JSON.stringify([cwd, revision, upstream?.name])
  const [upstreamRetry, setUpstreamRetry] = useState(0)
  const [upstreamHistory, setUpstreamHistory] = useState<{
    key: string
    entries: Commit[]
    loading: boolean
    error: string | null
  } | null>(null)
  const currentUpstream = upstreamHistory?.key === upstreamKey ? upstreamHistory : null
  const [selectedCommit, setSelectedCommit] = useState<Commit | null>(null)
  const [review, setReview] = useState<{
    client: WakuClient
    cwd: string
    sha: string
    files: ReviewFile[]
    completeContext: boolean
  } | null>(null)
  const [reviewError, setReviewError] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [allRefs, setAllRefs] = useState(false)
  const [selectedIndex, setSelectedIndex] = useState(0)
  const [page, setPage] = useState({ key: '', offset: 0, retry: 0 })
  const [search, setSearch] = useState<{
    key: string
    entries: Commit[]
    next: number | null
    loading: boolean
    error: string | null
  } | null>(null)
  const searchKey = JSON.stringify([historyKey, query.trim(), allRefs])
  const activeSearch = query.trim().length > 0
  const currentSearch = search?.key === searchKey ? search : null
  const searchRequest = page.key === searchKey ? page : { key: searchKey, offset: 0, retry: 0 }

  useEffect(() => {
    if (!activeSearch) return
    let active = true
    const { offset } = searchRequest
    setSearch((previous) => ({
      key: searchKey,
      entries: offset && previous?.key === searchKey ? previous.entries : [],
      next: null,
      loading: true,
      error: null,
    }))
    const timer = setTimeout(
      () => {
        const scope: CommitSearchScope = allRefs
          ? { type: 'allRefs' }
          : searchBase
            ? { type: 'base', branch: baseBranch }
            : { type: 'head' }
        void client
          .request({
            type: 'workspace',
            operation: { type: 'searchCommits', cwd, scope, query: query.trim(), offset },
          })
          .then((response) => {
            if (!active) return
            if (response.type !== 'workspace' || response.result.type !== 'commitSearch')
              throw new Error('Could not search commits.')
            const { entries, next_offset: next } = response.result
            setSearch((previous) => ({
              key: searchKey,
              entries:
                offset && previous?.key === searchKey
                  ? [
                      ...previous.entries,
                      ...entries.filter(
                        (entry) => !previous.entries.some((item) => item.sha === entry.sha),
                      ),
                    ]
                  : entries,
              next,
              loading: false,
              error: null,
            }))
          })
          .catch((cause) => {
            if (active)
              setSearch((previous) => ({
                key: searchKey,
                entries: previous?.key === searchKey ? previous.entries : [],
                next: null,
                loading: false,
                error: cause instanceof Error ? cause.message : 'Could not search commits.',
              }))
          })
      },
      offset === 0 ? 180 : 0,
    )
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [client, cwd, searchKey, searchRequest.offset, searchRequest.retry])

  useEffect(() => {
    setSelectedIndex(0)
  }, [searchKey])

  useEffect(() => {
    setSelectedCommit(null)
  }, [cwd, searchBase, baseBranch])
  useEffect(() => {
    let active = true
    setHistory((previous) => ({
      key: historyKey,
      entries: pages > 1 && previous?.key === historyKey ? previous.entries : [],
      hasMore: false,
      loading: true,
      error: null,
    }))
    void client
      .request({
        type: 'workspace',
        operation: searchBase
          ? {
              type: 'listBaseCommits',
              cwd,
              base: baseBranch,
              skip: (pages - 1) * pageSize,
              limit: pageSize,
            }
          : { type: 'listCommits', cwd, skip: (pages - 1) * pageSize, limit: pageSize },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'commits')
          throw new Error('Could not load Git history.')
        const entries = response.result.entries
        setHistory((previous) => ({
          key: historyKey,
          entries:
            pages > 1 && previous?.key === historyKey
              ? [
                  ...previous.entries,
                  ...entries.filter(
                    (entry) => !previous.entries.some((item) => item.sha === entry.sha),
                  ),
                ]
              : entries,
          hasMore: entries.length === pageSize,
          loading: false,
          error: null,
        }))
      })
      .catch((cause) => {
        if (active) {
          setHistory((previous) => ({
            key: historyKey,
            entries: previous?.key === historyKey ? previous.entries : [],
            hasMore: false,
            loading: false,
            error: cause instanceof Error ? cause.message : 'Could not load Git history.',
          }))
        }
      })
    return () => {
      active = false
    }
  }, [client, historyKey, pages, historyRetry])

  useEffect(() => {
    if (!upstreamExpanded || !upstream) return
    let active = true
    setUpstreamHistory({ key: upstreamKey, entries: [], loading: true, error: null })
    void client
      .request({
        type: 'workspace',
        operation: { type: 'listUpstreamCommits', cwd, skip: 0, limit: pageSize },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'commits')
          throw new Error('Could not load upstream commits.')
        setUpstreamHistory({
          key: upstreamKey,
          entries: response.result.entries,
          loading: false,
          error: null,
        })
      })
      .catch((cause) => {
        if (active)
          setUpstreamHistory({
            key: upstreamKey,
            entries: [],
            loading: false,
            error: cause instanceof Error ? cause.message : 'Could not load upstream commits.',
          })
      })
    return () => {
      active = false
    }
  }, [client, upstreamKey, upstreamExpanded, upstreamRetry])

  useEffect(() => {
    if (!selectedCommit) return
    let active = true
    setReview(null)
    setReviewError(null)
    const sha = selectedCommit.sha
    void (async () => {
      try {
        const data = await readCommitReview(client, cwd, sha)
        const files = await splitReviewPatch(data.patch, () => active)
        if (active && files)
          setReview({ client, cwd, sha, files, completeContext: data.completeContext })
      } catch (cause) {
        if (active)
          setReviewError(cause instanceof Error ? cause.message : 'Could not load commit diff.')
      }
    })()
    return () => {
      active = false
    }
  }, [client, cwd, selectedCommit?.sha])

  const currentReview =
    review?.client === client && review.cwd === cwd && review.sha === selectedCommit?.sha
      ? review
      : null
  const mergeBaseIndex = currentHistory?.entries.findIndex((entry) => entry.sha === mergeBase) ?? -1
  function laneFor(index: number): CommitLane {
    if (searchBase) return index === 0 ? 'baseHead' : 'base'
    if (mergeBaseIndex === 0 && index === 0) return 'baseHead'
    if (mergeBaseIndex > 0 && index === mergeBaseIndex) return 'firstBase'
    if (mergeBaseIndex >= 0 && index > mergeBaseIndex) return 'base'
    return index === 0 ? 'head' : 'worktree'
  }

  return (
    <section>
      <h3>History</h3>
      <div className={styles.searchRow}>
        <div className={styles.searchField}>
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <circle cx="11" cy="11" r="8" />
            <path d="m21 21-4.35-4.35" />
          </svg>
          <input
            ref={searchRef}
            className={styles.searchInput}
            aria-label="Search commits"
            placeholder="Search commits"
            value={query}
            onChange={(event) => {
              setPage({ key: '', offset: 0, retry: 0 })
              setQuery(event.target.value)
            }}
            onKeyDown={(event) => {
              if (event.key === 'Escape' && query) {
                event.preventDefault()
                event.stopPropagation()
                setPage({ key: '', offset: 0, retry: 0 })
                setQuery('')
                return
              }
              if (!activeSearch || !currentSearch?.entries.length) return
              if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                event.preventDefault()
                setSelectedIndex((index) =>
                  Math.max(
                    0,
                    Math.min(
                      currentSearch.entries.length - 1,
                      index + (event.key === 'ArrowDown' ? 1 : -1),
                    ),
                  ),
                )
              } else if (event.key === 'Enter') {
                event.preventDefault()
                const entry =
                  currentSearch.entries[Math.min(selectedIndex, currentSearch.entries.length - 1)]
                if (entry) setSelectedCommit(entry)
              }
            }}
          />
          {query && (
            <button
              type="button"
              className={styles.searchClear}
              aria-label="Clear search"
              onClick={() => {
                setPage({ key: '', offset: 0, retry: 0 })
                setQuery('')
                searchRef.current?.focus()
              }}
            >
              <svg
                width="12"
                height="12"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          )}
        </div>
        <select
          className={styles.searchScope}
          aria-label="Search scope"
          value={allRefs ? 'all' : 'current'}
          onChange={(event) => {
            setPage({ key: '', offset: 0, retry: 0 })
            setAllRefs(event.target.value === 'all')
          }}
        >
          <option value="current">{searchBase ? (baseBranch ?? 'Default base') : branch}</option>
          <option value="all">All refs</option>
        </select>
      </div>
      {!activeSearch && upstream && (
        <div>
          <button
            type="button"
            className={styles.upstreamHeader}
            aria-expanded={upstreamExpanded}
            onClick={() => setUpstreamExpanded((value) => !value)}
          >
            <svg
              width="10"
              height="10"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d={upstreamExpanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
            </svg>
            <span className={styles.upstreamName}>{upstream.name}</span>
            {upstream.behind > 0 && (
              <span className={styles.upstreamCount} aria-label={`${upstream.behind} behind`}>
                <svg
                  width="10"
                  height="10"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M12 5v14m-7-7 7 7 7-7" />
                </svg>
                {upstream.behind}
              </span>
            )}
            {upstream.ahead > 0 && (
              <span className={styles.upstreamCount} aria-label={`${upstream.ahead} ahead`}>
                <svg
                  width="10"
                  height="10"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M12 19V5M5 12l7-7 7 7" />
                </svg>
                {upstream.ahead}
              </span>
            )}
          </button>
          {upstreamExpanded && (
            <div>
              {currentUpstream?.entries.map((entry) => (
                <GitHistoryRow
                  key={entry.sha}
                  commit={entry}
                  selected={selectedCommit?.sha === entry.sha}
                  onOpen={() => setSelectedCommit(entry)}
                />
              ))}
              {(!currentUpstream || currentUpstream.loading) && (
                <p role="status">Loading upstream commits…</p>
              )}
              {currentUpstream?.error && (
                <p role="alert">
                  {currentUpstream.error}{' '}
                  <button type="button" onClick={() => setUpstreamRetry((value) => value + 1)}>
                    Retry
                  </button>
                </p>
              )}
              {currentUpstream &&
                !currentUpstream.loading &&
                !currentUpstream.error &&
                !currentUpstream.entries.length && <p>Up to date.</p>}
            </div>
          )}
        </div>
      )}
      {!activeSearch && currentHistory?.error && (
        <p role="alert">
          {currentHistory.error}{' '}
          <button type="button" onClick={() => setHistoryRetry((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      {(activeSearch ? (currentSearch?.entries ?? []) : (currentHistory?.entries ?? [])).map(
        (commit, index) => (
          <GitHistoryRow
            key={commit.sha}
            commit={commit}
            lane={activeSearch ? undefined : laneFor(index)}
            selected={
              (activeSearch && selectedIndex === index) || selectedCommit?.sha === commit.sha
            }
            unpushed={!activeSearch && !searchBase && index < (upstream?.ahead ?? 0)}
            onOpen={() => setSelectedCommit(commit)}
          />
        ),
      )}
      {activeSearch && (!currentSearch || currentSearch.loading) && (
        <p role="status">Searching commits…</p>
      )}
      {activeSearch && currentSearch?.error && <p role="alert">{currentSearch.error}</p>}
      {activeSearch &&
        currentSearch &&
        !currentSearch.loading &&
        !currentSearch.error &&
        !currentSearch.entries.length && <p>No matching commits.</p>}
      {activeSearch &&
        currentSearch &&
        !currentSearch.loading &&
        (currentSearch.error || currentSearch.next !== null) && (
          <button
            type="button"
            onClick={() =>
              setPage({
                key: searchKey,
                offset: currentSearch.error ? searchRequest.offset : currentSearch.next!,
                retry: searchRequest.retry + 1,
              })
            }
          >
            {currentSearch.error ? 'Retry' : 'Show more'}
          </button>
        )}
      {!activeSearch && (!currentHistory || currentHistory.loading) && (
        <p role="status">Loading history…</p>
      )}
      {!activeSearch &&
        currentHistory &&
        !currentHistory.loading &&
        !currentHistory.error &&
        !currentHistory.entries.length && <p>No commits.</p>}
      {!activeSearch && currentHistory?.hasMore && !currentHistory.loading && (
        <button type="button" onClick={() => setHistoryPage({ key: historyKey, page: pages + 1 })}>
          Show more
        </button>
      )}
      {selectedCommit && (
        <section>
          <h3>{selectedCommit.subject}</h3>
          {selectedCommit && (
            <div>
              <p>
                {selectedCommit.short_sha} · {selectedCommit.author} ·{' '}
                {new Date(selectedCommit.authored_at * 1000).toLocaleString()}
              </p>
              {selectedCommit.body && <pre className={styles.patch}>{selectedCommit.body}</pre>}
              <p>
                +{selectedCommit.additions} −{selectedCommit.deletions}
              </p>
            </div>
          )}
          {reviewError && <p role="alert">{reviewError}</p>}
          {!currentReview && !reviewError && <p role="status">Loading diff…</p>}
          {currentReview && !currentReview.completeContext && (
            <p>Some unchanged context is unavailable.</p>
          )}
          {currentReview && (
            <ReviewFiles
              key={selectedCommit.sha}
              files={currentReview.files}
              completeContext={currentReview.completeContext}
            />
          )}
        </section>
      )}
    </section>
  )
}
