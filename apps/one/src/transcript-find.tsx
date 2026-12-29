import type { TranscriptWindow, WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { transcriptFindStart, type TurnNavigation } from './transcript-turn-navigation'
import { DesktopLanguage, desktopText } from './desktop-language'
import { useContext, useEffect, useImperativeHandle, useRef, useState } from 'react'
import { findRetainedTranscript } from './transcript-find-pages'
import {
  findWindowMessages,
  transcriptGroups,
  transcriptFindStatus,
  type TranscriptTotals,
} from './transcript-find-groups'
import { findLegacyTranscript } from './legacy-transcript-find'
import { createTranscriptFindRefresh, retainedTranscriptMatch } from './transcript-find-refresh'
import type { LiveTranscript } from './live-transcript'
import { findLiveTranscript, type FindMatch, type LiveFindSnapshot } from './live-transcript-find'
import styles from './transcript-find.style'
import { outputFind, type OutputFind } from './transcript-output-find'

/** Search the daemon's retained transcript without loading its full history. */
export function TranscriptFind({
  client,
  taskId,
  initialQuery,
  inputRef,
  moveRef,
  liveChange,
  loadedWindow,
  turnNavigation,
  onFind,
  onOutputFind,
  onClose,
}: {
  client: WakuClient
  taskId: string
  initialQuery: string
  moveRef?: React.RefObject<((delta: 1 | -1) => void) | null>
  inputRef: React.RefObject<HTMLInputElement | null>
  loadedWindow: TranscriptWindow | null
  turnNavigation?: TurnNavigation
  liveChange?: LiveTranscript | null
  onFind: (match: FindMatch) => void
  onOutputFind: (find: OutputFind | null) => void
  onClose: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const [query, setQuery] = useState(initialQuery)
  useEffect(() => {
    if (initialQuery) inputRef.current?.select()
  }, [initialQuery, inputRef])
  const [matches, setMatches] = useState<FindMatch[]>([])
  const [selected, setSelected] = useState(0)
  useEffect(() => {
    onOutputFind(outputFind(query, matches, selected))
  }, [query, matches, selected, onOutputFind])
  useEffect(() => () => onOutputFind(null), [onOutputFind])
  const [loading, setLoading] = useState(false)
  const [totals, setTotals] = useState<TranscriptTotals | null>(null)
  const loaded = useRef<Awaited<ReturnType<typeof findWindowMessages>>>(null)
  const scanningWindow = useRef(false)
  const latestWindow = useRef(loadedWindow)
  latestWindow.current = loadedWindow
  const [error, setError] = useState<string | null>(null)
  const find = useRef(onFind)
  find.current = onFind
  const currentMatches = useRef<FindMatch[]>([])
  const currentSelected = useRef(0)
  const refresh = useRef<ReturnType<typeof createTranscriptFindRefresh> | null>(null)
  const liveRefresh = useRef<ReturnType<typeof createTranscriptFindRefresh> | null>(null)
  const liveLatest = useRef(liveChange)
  liveLatest.current = liveChange
  const savedMatches = useRef<FindMatch[]>([])
  const savedComplete = useRef(false)
  const liveMatches = useRef<LiveFindSnapshot | null>(null)
  const firstReveal = useRef(true)
  function reveal(match: FindMatch) {
    const live = liveLatest.current
    const covered = loaded.current?.covered.get(match.entryId)
    // A loaded message already has a row. Keep the live renderer attached
    // instead of opening a historical window for a static message.
    if (
      live?.session.id === taskId &&
      !match.live &&
      (match.field === 'content' || match.field === 'displayContent') &&
      live.entrySequences.has(match.entryId) &&
      covered != null &&
      (match.offset ?? 0) + (match.len ?? 0) <= covered
    ) {
      find.current({ ...match, live: { rowKey: 'message-' + match.entryId } })
    } else find.current(match)
  }
  function publish() {
    if (scanningWindow.current) return
    // A mutable reply may have replaced the saved text before the first
    // jump. Wait for the live overlay before committing a reveal.
    if (firstReveal.current && liveLatest.current?.session.id === taskId && !liveMatches.current)
      return
    const { matches: merged, totals } = transcriptGroups(
      loaded.current,
      savedMatches.current,
      savedComplete.current,
      liveMatches.current,
      client.transcriptWindowsAvailable,
    )
    const index = firstReveal.current && totals.loaded
      ? transcriptFindStart(turnNavigation, merged)
      : retainedTranscriptMatch(currentMatches.current, currentSelected.current, merged)
    currentMatches.current = merged
    currentSelected.current = index
    setMatches(merged)
    setSelected(index)
    setTotals(totals)
    if (firstReveal.current && merged.length) {
      firstReveal.current = false
      reveal(merged[index]!)
    }
  }
  useEffect(() => {
    let active = true
    let initial = true
    savedMatches.current = []
    savedComplete.current = false
    liveMatches.current = null
    firstReveal.current = true
    currentMatches.current = []
    currentSelected.current = 0
    setMatches([])
    setSelected(0)
    setError(null)
    setTotals(null)
    loaded.current = null
    scanningWindow.current = false
    if (!query) {
      setLoading(false)
      return
    }
    setLoading(true)
    const origin =
      client.transcriptWindowsAvailable && latestWindow.current?.sessionId === taskId
        ? latestWindow.current
        : null
    scanningWindow.current = !!origin
    const coordinator = createTranscriptFindRefresh(async () => {
      const firstScan = initial
      try {
        setError(null)
        // Freeze the query's origin. Revealing an older result replaces
        // the visible window and must not change the navigation group.
        if (firstScan && origin) {
          const result = await findWindowMessages(origin, query, () => active)
          if (!active) return
          loaded.current = result
          scanningWindow.current = false
          publish()
        }
        let result
        if (!client.transcriptWindowsAvailable) {
          const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
          if (!active) return
          if (response.type !== 'session' || !response.session || response.session.id !== taskId)
            throw new Error('Could not search this transcript.')
          result = await findLegacyTranscript(response.session, query, () => active)
        } else {
          result = await findRetainedTranscript(
            client,
            taskId,
            query,
            () => active,
            firstScan
              ? (page) => {
                  savedMatches.current = page
                  publish()
                }
              : undefined,
          )
        }
        if (!active || !result) return
        savedMatches.current = result.matches
        savedComplete.current = result.complete
        publish()
        initial = false
      } catch (cause) {
        if (active) {
          if (currentMatches.current.length) initial = false
          setError(cause instanceof Error ? cause.message : 'Could not search this transcript.')
        }
      } finally {
        if (active) setLoading(false)
      }
    })
    refresh.current = coordinator
    coordinator.schedule(90)
    return () => {
      active = false
      coordinator.stop()
      if (refresh.current === coordinator) refresh.current = null
    }
  }, [client, taskId, query])
  useEffect(() => {
    let active = true
    if (!query) return
    const coordinator = createTranscriptFindRefresh(async () => {
      const snapshot = liveLatest.current
      if (!snapshot || snapshot.session.id !== taskId) {
        liveMatches.current = null
        if (active) publish()
        return
      }
      const result = await findLiveTranscript(
        snapshot,
        query,
        () => active && liveLatest.current === snapshot,
      )
      if (!active || !result || liveLatest.current !== snapshot) return
      liveMatches.current = result
      publish()
    }, 250)
    liveRefresh.current = coordinator
    coordinator.schedule(90)
    return () => {
      active = false
      coordinator.stop()
      if (liveRefresh.current === coordinator) liveRefresh.current = null
    }
  }, [client, taskId, query])
  useEffect(() => {
    refresh.current?.schedule()
    liveRefresh.current?.schedule(250)
  }, [liveChange])
  useImperativeHandle(moveRef, () => move)
  function move(delta: number) {
    const current = currentMatches.current
    if (!current.length) return
    const index = (currentSelected.current + delta + current.length) % current.length
    currentSelected.current = index
    setSelected(index)
    reveal(current[index]!)
  }
  return (
    <div
      className={styles.bar}
      role="search"
      aria-label="Find in task"
      onKeyDown={(event) => {
        if (event.defaultPrevented || event.nativeEvent.isComposing) return
        if (event.key === 'Escape') {
          event.preventDefault()
          event.stopPropagation()
          onClose()
        } else if (
          event.key === 'Enter' &&
          !event.altKey &&
          !event.metaKey &&
          !event.ctrlKey &&
          !(event.target as HTMLElement | null)?.closest('button')
        ) {
          event.preventDefault()
          event.stopPropagation()
          move(event.shiftKey ? -1 : 1)
        }
      }}
    >
      <Input
        ref={inputRef}
        autoFocus
        className={styles.input}
        aria-label={desktopText(locale, 'input.find')}
        placeholder={desktopText(locale, 'input.find')}
        value={query}
        onValueChange={setQuery}
      />
      <span className={styles.count} role="status">
        {error ??
          (totals
            ? transcriptFindStatus(locale, query, loading, selected, totals)
            : query
              ? desktopText(locale, 'find.searching')
              : '')}
      </span>
      <button
        type="button"
        className={styles.button}
        aria-label={desktopText(locale, 'find.previous_match')}
        disabled={!matches.length}
        onClick={() => move(-1)}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="m5 12 7-7 7 7" />
          <path d="M12 19V5" />
        </svg>
      </button>
      <button
        type="button"
        className={styles.button}
        aria-label={desktopText(locale, 'find.next_match')}
        disabled={!matches.length}
        onClick={() => move(1)}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M12 5v14" />
          <path d="m19 12-7 7-7-7" />
        </svg>
      </button>
      <button
        type="button"
        className={styles.button}
        aria-label={desktopText(locale, 'find.close')}
        onClick={onClose}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    </div>
  )
}
