import { taskPanelElement } from './task-panel'
import { githubRemoteBase } from './git-commit-links'
import {
  historyScope,
  historySearchChange,
  historySearchKey,
  historySelection,
  restoreHistoryFocus,
} from './git-history-search'
import type { UpstreamStatus, WakuClient } from '@waku/client'
import {
  useMemo,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react'
import { useCommitOverview } from './git-commit-overview'
import { GitHistoryRow, type CommitLane } from './git-history-row'
import { commitForCheckout } from './git-commit-overview-state'
import { desktopText, DesktopLanguage } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { VirtualList } from 'one/ui'
import {
  finishHistoryPage,
  nearHistoryEnd,
  nextHistoryPage,
  pageSize,
  readHistoryPage,
  refreshHistory,
  retryHistory,
} from './git-history-pages'
import { createButton } from 'onyxia/pandacss'
import styles from './git-history.style'

const More = createButton(() => styles.more)
const Clear = createButton(() => styles.searchClear)
const Upstream = createButton(() => styles.upstreamHeader)

function LoadingHistory() {
  const locale = useContext(DesktopLanguage)
  return (
    <div
      className={styles.loading}
      role="status"
      aria-label={desktopText(locale, 'activity.loading')}
    >
      <GitActionIcon name="loading" size={12} />
    </div>
  )
}

function BranchCounts({ upstream }: { upstream: UpstreamStatus }) {
  const locale = useContext(DesktopLanguage)
  return (
    <>
      {(['behind', 'ahead'] as const).map((direction) => {
        const count = upstream[direction]
        if (!count) return null
        const key =
          direction === 'behind'
            ? count === 1
              ? 'sync.behind_one'
              : 'sync.behind_many'
            : count === 1
              ? 'sync.ahead_one'
              : 'sync.ahead_many'
        return (
          <span
            key={direction}
            className={styles.upstreamCount}
            aria-label={desktopText(locale, key, { count, upstream: upstream.name })}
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
              <path
                d={direction === 'behind' ? 'M12 5v14m-7-7 7 7 7-7' : 'M12 19V5m-7 7 7-7 7 7'}
              />
            </svg>
            {count}
          </span>
        )
      })}
    </>
  )
}

type WorkspaceResult = Extract<
  Awaited<ReturnType<WakuClient['request']>>,
  { type: 'workspace' }
>['result']
type Commit = Extract<WorkspaceResult, { type: 'commits' }>['entries'][number]
const commitKey = (commit: Commit) => commit.sha

export function GitHistory({
  taskId,
  client,
  cwd,
  revision,
  searchRef,
  baseBranch,
  searchBase,
  local,
  origin,
  branch,
  upstream,
  mergeBase,
}: {
  client: WakuClient
  cwd: string
  taskId: string
  revision: number
  searchRef: RefObject<HTMLInputElement | null>
  baseBranch: string | null
  searchBase: boolean
  local: boolean
  origin: string | null
  branch: string | null
  upstream: UpstreamStatus | null
  mergeBase: string | null
}) {
  const locale = useContext(DesktopLanguage)
  const historySource = JSON.stringify([cwd, revision, searchBase, baseBranch])
  const historyGeneration = useRef({ source: historySource, value: 0 })
  if (historyGeneration.current.source !== historySource) {
    historyGeneration.current = {
      source: historySource,
      value: historyGeneration.current.value + 1,
    }
  }
  const historyKey = JSON.stringify([historySource, historyGeneration.current.value])
  const historyScopeKey = JSON.stringify([cwd, searchBase, baseBranch])
  const [history, setHistory] = useState(() => ({
    client,
    scope: historyScopeKey,
    revision,
    pages: refreshHistory(),
  }))
  const sameCheckout = history.client === client && history.scope === historyScopeKey
  if (!sameCheckout || revision !== history.revision) {
    setHistory({
      client,
      scope: historyScopeKey,
      revision,
      pages: refreshHistory(sameCheckout ? history.pages.entries : []),
    })
  }
  const currentHistory = history.pages
  const pendingPage = currentHistory.pending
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
  const { view, dispatch } = useCommitOverview()
  const selectedRequest = commitForCheckout(view, { client, cwd, taskId })?.request
  const selectedCommit = selectedRequest?.commit
  // Carry the live fields across sidebar remounts without rerendering the
  // diff or restarting its request on every keystroke.
  const savedFields = selectedRequest?.history?.fields
  const [query, setQuery] = useState(() => savedFields?.current.query ?? '')
  const [allRefs, setAllRefs] = useState(() => savedFields?.current.allRefs ?? false)
  useLayoutEffect(() => {
    if (savedFields) savedFields.current = { query, allRefs }
  }, [savedFields, query, allRefs])
  const [selectedIndex, setSelectedIndex] = useState(0)
  const [page, setPage] = useState<ReturnType<typeof historySearchChange>>(null)
  const [search, setSearch] = useState<{
    key: string
    entries: Commit[]
    next: number | null
    loading: boolean
    failed: boolean
  } | null>(null)
  const searchKey = JSON.stringify([historyKey, query.trim(), allRefs])
  const searchScope = historyScope(locale, branch ?? '', searchBase, baseBranch, allRefs)
  const activeSearch = branch !== null && query.trim().length > 0
  const currentSearch = search?.key === searchKey ? search : null
  const selectedResult =
    currentSearch?.entries[Math.min(selectedIndex, currentSearch.entries.length - 1)]
  const searchRequest = page?.key === searchKey ? page : { offset: 0, retry: 0, delay: 0 }

  function editSearch(value: string) {
    setQuery(value)
    const change = historySearchChange(query, value, historyKey, allRefs)
    if (!change) return
    setSearch(null)
    setPage(change)
  }

  function clearSearch() {
    editSearch('')
    searchRef.current?.focus()
  }

  useEffect(() => {
    if (!activeSearch) return
    let active = true
    const { offset } = searchRequest
    setSearch((previous) => ({
      key: searchKey,
      entries: offset && previous?.key === searchKey ? previous.entries : [],
      next: null,
      loading: true,
      failed: false,
    }))
    const timer = setTimeout(() => {
      void client
        .request({
          type: 'workspace',
          operation: {
            type: 'searchCommits',
            cwd,
            scope: searchScope.scope,
            query: query.trim(),
            offset,
          },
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
            failed: false,
          }))
        })
        .catch(() => {
          if (active)
            setSearch((previous) => ({
              key: searchKey,
              entries: previous?.key === searchKey ? previous.entries : [],
              next: null,
              loading: false,
              failed: true,
            }))
        })
    }, searchRequest.delay)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [
    client,
    cwd,
    activeSearch,
    searchKey,
    searchRequest.offset,
    searchRequest.retry,
    searchRequest.delay,
  ])

  useEffect(() => {
    setSelectedIndex(0)
  }, [searchKey])

  useEffect(() => {
    if (!pendingPage) return
    let active = true
    const finish = (result: Commit[] | Error) => {
      if (!active) return
      setHistory((previous) => ({
        ...previous,
        pages: finishHistoryPage(previous.pages, pendingPage, result),
      }))
    }
    void readHistoryPage(client, cwd, searchBase, baseBranch, pendingPage)
      .then(finish)
      .catch((cause) =>
        finish(cause instanceof Error ? cause : new Error('Could not load Git history.')),
      )
    return () => {
      active = false
    }
  }, [client, cwd, searchBase, baseBranch, pendingPage])

  function loadMore() {
    if (activeSearch || pendingPage || !currentHistory.hasMore || currentHistory.failed) return
    setHistory((previous) => {
      if (previous.pages !== currentHistory) return previous
      return { ...previous, pages: nextHistoryPage(previous.pages) }
    })
  }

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

  function toggleCommit(entry: Commit) {
    if (view && selectedCommit?.sha === entry.sha) {
      dispatch({ type: 'close', request: view.request })
      return
    }
    const request = {
      client,
      cwd,
      commit: entry,
      local,
      githubBase: githubRemoteBase(origin),
      history: { taskId, search: activeSearch, fields: { current: { query, allRefs } } },
      restore: () => restoreHistoryFocus(searchRef.current, taskPanelElement()),
    }
    dispatch({ type: 'open', request })
  }
  function requestSearchPage() {
    if (!currentSearch || currentSearch.loading) return
    const offset = currentSearch.failed ? searchRequest.offset : currentSearch.next
    if (offset !== null)
      setPage({ key: searchKey, offset, retry: searchRequest.retry + 1, delay: 0 })
  }

  const mergeBaseIndex = useMemo(
    () => (mergeBase ? currentHistory.entries.findIndex((entry) => entry.sha === mergeBase) : -1),
    [currentHistory.entries, mergeBase],
  )
  function laneFor(index: number): CommitLane {
    if (searchBase) return index === 0 ? 'baseHead' : 'base'
    if (mergeBaseIndex === 0 && index === 0) return 'baseHead'
    if (mergeBaseIndex > 0 && index === mergeBaseIndex) return 'firstBase'
    if (mergeBaseIndex >= 0 && index > mergeBaseIndex) return 'base'
    return index === 0 ? 'head' : 'worktree'
  }

  const upstreamHeader = upstream && (
    <div>
      <Upstream
        type="button"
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
        <BranchCounts upstream={upstream} />
      </Upstream>
      {upstreamExpanded && (
        <div>
          {currentUpstream?.entries.map((entry) => (
            <GitHistoryRow
              key={entry.sha}
              commit={entry}
              selected={selectedCommit?.sha === entry.sha}
              onOpen={() => toggleCommit(entry)}
            />
          ))}
          {(!currentUpstream || currentUpstream.loading) && <LoadingHistory />}
          {currentUpstream?.error && (
            <p role="alert">
              {currentUpstream.error}{' '}
              <button type="button" onClick={() => setUpstreamRetry((value) => value + 1)}>
                {desktopText(locale, 'common.retry')}
              </button>
            </p>
          )}
          {currentUpstream &&
            !currentUpstream.loading &&
            !currentUpstream.error &&
            !currentUpstream.entries.length && (
              <div className={styles.empty} data-upstream="">
                {desktopText(locale, 'git_panel.up_to_date')}
              </div>
            )}
        </div>
      )}
    </div>
  )

  return (
    <section
      className={styles.history}
      onKeyDown={(event) => {
        if (
          event.defaultPrevented ||
          event.key !== 'Escape' ||
          (event.target as HTMLElement).closest('select, [role="menu"], [role="listbox"]')
        )
          return
        if (historySearchKey(event, event.nativeEvent.isComposing, query, 0, false) !== 'clear')
          return
        event.preventDefault()
        event.stopPropagation()
        clearSearch()
      }}
    >
      <h3 className={styles.status}>{desktopText(locale, 'git_panel.commits')}</h3>
      {branch !== null && (
        <>
          <div className={styles.branch}>
            <GitActionIcon name="branch" size={11} />
            <span className={styles.upstreamName}>{branch}</span>
            {upstream && <BranchCounts upstream={upstream} />}
          </div>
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
                aria-label={desktopText(locale, 'git_panel.search_commits')}
                placeholder={desktopText(locale, 'git_panel.search_commits')}
                value={query}
                onChange={(event) => editSearch(event.target.value)}
                onKeyDown={(event) => {
                  const entries = currentSearch?.entries ?? []
                  const action = historySearchKey(
                    event,
                    event.nativeEvent.isComposing,
                    query,
                    entries.length,
                    !!currentSearch?.failed,
                  )
                  if (action === null) return
                  event.preventDefault()
                  event.stopPropagation()
                  if (action === 'clear') clearSearch()
                  else if (action === 'retry') requestSearchPage()
                  else if (action === 'open') {
                    if (selectedResult) toggleCommit(selectedResult)
                  } else
                    setSelectedIndex((index) => historySelection(index, entries.length, action))
                }}
              />
              {activeSearch && (
                <Clear
                  type="button"
                  aria-label={desktopText(locale, 'git_panel.clear_search')}
                  onClick={clearSearch}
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
                </Clear>
              )}
            </div>
            <select
              className={styles.searchScope}
              aria-label={
                desktopText(locale, 'git_panel.search_commits') +
                ' · ' +
                (allRefs ? searchScope.all : searchScope.current)
              }
              value={allRefs ? 'all' : 'current'}
              onChange={(event) => {
                const next = event.target.value === 'all'
                if (next === allRefs) return
                setPage(null)
                setSearch(null)
                setAllRefs(next)
              }}
            >
              <option value="current">{searchScope.current}</option>
              <option value="all">{searchScope.all}</option>
            </select>
          </div>
        </>
      )}
      {activeSearch && (
        <div className={styles.searchResults}>
          {currentSearch?.entries.map((commit) => (
            <GitHistoryRow
              key={commit.sha}
              commit={commit}
              highlighted={selectedResult === commit}
              selected={selectedResult === commit}
              onOpen={() => toggleCommit(commit)}
            />
          ))}
          {(!currentSearch || currentSearch.loading) && (
            <div className={styles.status} role="status">
              {desktopText(locale, 'git_panel.searching_commits')}
            </div>
          )}
          {currentSearch?.failed && (
            <div className={styles.status} role="alert">
              {desktopText(locale, 'git_panel.search_failed')}
            </div>
          )}
          {currentSearch &&
            !currentSearch.loading &&
            !currentSearch.failed &&
            !currentSearch.entries.length && (
              <div className={styles.status} role="status">
                {desktopText(locale, 'git_panel.no_matching_commits')}
              </div>
            )}
          {currentSearch &&
            !currentSearch.loading &&
            (currentSearch.failed || currentSearch.next !== null) && (
              <More type="button" onClick={requestSearchPage}>
                {desktopText(
                  locale,
                  currentSearch.failed ? 'common.retry' : 'git_panel.search_more',
                )}
              </More>
            )}
        </div>
      )}
      <div className={activeSearch ? styles.hidden : styles.log}>
        <VirtualList
          key={historyScopeKey}
          items={currentHistory.entries}
          itemKey={commitKey}
          estimatedRowHeight={26}
          style={styles.virtualList}
          header={upstreamHeader}
          onScroll={({ content, viewport, offset }) => {
            if (nearHistoryEnd(content.height, viewport.height, offset.y)) loadMore()
          }}
          onRange={({ end }) => {
            if (end >= currentHistory.entries.length) loadMore()
          }}
          footer={
            pendingPage ? (
              <LoadingHistory />
            ) : currentHistory.failed ? (
              <div role="alert">
                {currentHistory.failed.message}
                <More
                  type="button"
                  onClick={() =>
                    setHistory((previous) => ({
                      ...previous,
                      pages: retryHistory(previous.pages),
                    }))
                  }
                >
                  {desktopText(locale, 'common.retry')}
                </More>
              </div>
            ) : !currentHistory.entries.length ? (
              <div className={styles.empty}>{desktopText(locale, 'git_panel.no_commits')}</div>
            ) : null
          }
          renderItem={(commit, index) => (
            <GitHistoryRow
              commit={commit}
              lane={laneFor(index)}
              selected={selectedCommit?.sha === commit.sha}
              unpushed={!searchBase && index < (upstream?.ahead ?? 0)}
              onOpen={() => toggleCommit(commit)}
            />
          )}
        />
      </div>
    </section>
  )
}
