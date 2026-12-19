import type { CommitSearchScope, WakuClient } from '@waku/client'
import { useEffect, useState, type RefObject } from 'react'
import { ReviewFiles } from './review-files'
import { readCommitReview, splitReviewPatch, type ReviewFile } from './workspace-review-data'
import styles from './git-panel.style'

type WorkspaceResult = Extract<
  Awaited<ReturnType<WakuClient['request']>>,
  { type: 'workspace' }
>['result']
type Commit = Extract<WorkspaceResult, { type: 'commits' }>['entries'][number]
const pageSize = 30

export function GitHistory({
  client,
  cwd,
  revision,
  searchRef,
  baseBranch,
  searchBase,
  branch,
}: {
  client: WakuClient
  cwd: string
  revision: number
  searchRef: RefObject<HTMLInputElement | null>
  baseBranch: string | null
  searchBase: boolean
  branch: string
}) {
  const [commits, setCommits] = useState<Commit[]>([])
  const [pages, setPages] = useState(1)
  const [hasMore, setHasMore] = useState(false)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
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
  const searchKey = JSON.stringify([cwd, revision, query.trim(), allRefs, searchBase, baseBranch])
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
    setPages(1)
  }, [cwd, revision])
  useEffect(() => {
    setSelectedCommit(null)
  }, [cwd])
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'listCommits', cwd, skip: (pages - 1) * pageSize, limit: pageSize },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'commits')
          throw new Error('Could not load Git history.')
        const entries = response.result.entries
        setCommits((previous) =>
          pages === 1
            ? entries
            : [
                ...previous,
                ...entries.filter((entry) => !previous.some((item) => item.sha === entry.sha)),
              ],
        )
        setHasMore(entries.length === pageSize)
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setError(cause instanceof Error ? cause.message : 'Could not load Git history.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [client, cwd, revision, pages])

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
      {!activeSearch && error && <p role="alert">{error}</p>}
      {(activeSearch ? (currentSearch?.entries ?? []) : commits).map((commit, index) => (
        <button
          className={styles.row}
          type="button"
          key={commit.sha}
          aria-current={activeSearch && selectedIndex === index ? 'true' : undefined}
          onClick={() => setSelectedCommit(commit)}
        >
          <span>{commit.short_sha}</span>
          <span>{commit.subject}</span>
        </button>
      ))}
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
      {!activeSearch && loading && <p role="status">Loading history…</p>}
      {!activeSearch && hasMore && !loading && (
        <button type="button" onClick={() => setPages((value) => value + 1)}>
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
