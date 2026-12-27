import type { TranscriptFindCursor, WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { DesktopLanguage, desktopText, findStatus } from './desktop-language'
import { useContext, useEffect, useRef, useState } from 'react'
import { findLegacyTranscript } from './legacy-transcript-find'
import { createTranscriptFindRefresh, retainedTranscriptMatch } from './transcript-find-refresh'
import type { LiveTranscript } from './live-transcript'
import {
  findLiveTranscript,
  mergeLiveTranscriptMatches,
  type FindMatch,
  type LiveFindSnapshot,
} from './live-transcript-find'
import styles from './transcript-find.style'
import { outputFind, type OutputFind } from './transcript-output-find'

/** Search the daemon's retained transcript without loading its full history. */
export function TranscriptFind({
  client,
  taskId,
  initialQuery,
  inputRef,
  liveChange,
  onFind,
  onOutputFind,
  onClose,
}: {
  client: WakuClient
  taskId: string
  initialQuery: string
  inputRef: React.RefObject<HTMLInputElement | null>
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
  const [complete, setComplete] = useState(false)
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
  function publish() {
    const all = mergeLiveTranscriptMatches(savedMatches.current, liveMatches.current)
    const merged = all.slice(0, 500)
    const index = retainedTranscriptMatch(currentMatches.current, currentSelected.current, merged)
    currentMatches.current = merged
    currentSelected.current = index
    setMatches(merged)
    setSelected(index)
    setComplete(
      savedComplete.current && (liveMatches.current?.complete ?? true) && all.length <= 500,
    )
    if (firstReveal.current && merged.length) {
      firstReveal.current = false
      find.current(merged[0]!)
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
    setComplete(false)
    if (!query) {
      setLoading(false)
      return
    }
    setLoading(true)
    const coordinator = createTranscriptFindRefresh(async () => {
      const firstScan = initial
      let found: FindMatch[] = []
      let scanComplete = false
      let capped = false
      try {
        setError(null)
        if (!client.transcriptWindowsAvailable) {
          const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
          if (!active) return
          if (response.type !== 'session' || !response.session || response.session.id !== taskId)
            throw new Error('Could not search this transcript.')
          const result = await findLegacyTranscript(response.session, query, () => active)
          if (!active || !result) return
          found = result.matches
          scanComplete = result.complete
        } else {
          let cursor: TranscriptFindCursor | null = null
          let revision: number | undefined
          let previousCursor = ''
          while (active) {
            const response = await client.request({
              type: 'findTranscript',
              request: {
                sessionId: taskId,
                query,
                cursor,
                ...(revision == null ? {} : { knownRevision: revision }),
              },
            })
            if (!active) return
            if (response.type !== 'transcriptFind' || response.result.sessionId !== taskId)
              throw new Error('Could not search this transcript.')
            const result = response.result
            if (revision != null && result.revision !== revision)
              throw new Error('The transcript changed. Search again.')
            revision = result.revision
            capped ||= found.length + result.matches.length > 500
            found = [...found, ...result.matches].slice(0, 500)
            if (firstScan) {
              savedMatches.current = found
              publish()
            }
            if (result.complete || found.length >= 500 || !result.cursor) {
              scanComplete = result.complete && result.indexComplete && !capped
              break
            }
            const nextCursor = JSON.stringify(result.cursor)
            if (nextCursor === previousCursor)
              throw new Error('The transcript search could not continue.')
            previousCursor = nextCursor
            cursor = result.cursor
          }
        }
        if (!active) return
        savedMatches.current = found
        savedComplete.current = scanComplete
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
  function move(delta: number) {
    const current = currentMatches.current
    if (!current.length) return
    const index = (currentSelected.current + delta + current.length) % current.length
    currentSelected.current = index
    setSelected(index)
    onFind(current[index]!)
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
          event.key === 'Enter' && !event.altKey && !event.metaKey && !event.ctrlKey &&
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
          findStatus(locale, query, loading && !matches.length ? undefined : {
            current: selected,
            total: matches.length,
            limited: !complete,
          })}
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
      <button type="button" className={styles.button} aria-label={desktopText(locale, 'find.close')} onClick={onClose}>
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
