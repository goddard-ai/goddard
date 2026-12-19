import type { TranscriptFindCursor, TranscriptFindMatch, WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { findLegacyTranscript } from './legacy-transcript-find'
import { createTranscriptFindRefresh, retainedTranscriptMatch } from './transcript-find-refresh'
import styles from './transcript-find.style'

/** Search the daemon's retained transcript without loading its full history. */
export function TranscriptFind({
  client,
  taskId,
  liveChange,
  onFind,
  onClose,
}: {
  client: WakuClient
  taskId: string
  liveChange?: unknown
  onFind: (match: Pick<TranscriptFindMatch, 'entryId'>) => void
  onClose: () => void
}) {
  const [query, setQuery] = useState('')
  const [matches, setMatches] = useState<Pick<TranscriptFindMatch, 'entryId'>[]>([])
  const [selected, setSelected] = useState(0)
  const [loading, setLoading] = useState(false)
  const [complete, setComplete] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const find = useRef(onFind)
  find.current = onFind
  const currentMatches = useRef<Pick<TranscriptFindMatch, 'entryId'>[]>([])
  const currentSelected = useRef(0)
  const refresh = useRef<ReturnType<typeof createTranscriptFindRefresh> | null>(null)
  useEffect(() => {
    let active = true
    let initial = true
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
      let found: Pick<TranscriptFindMatch, 'entryId'>[] = []
      let scanComplete = false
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
            const first = found.length === 0
            found = [...found, ...result.matches].slice(0, 500)
            if (firstScan) {
              currentMatches.current = found
              setMatches(found)
              if (first && found.length) find.current(found[0]!)
            }
            if (result.complete || found.length >= 500 || !result.cursor) {
              scanComplete = result.complete && result.indexComplete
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
        const index = retainedTranscriptMatch(
          currentMatches.current,
          currentSelected.current,
          found,
        )
        if (firstScan && !client.transcriptWindowsAvailable && found.length) find.current(found[0]!)
        currentMatches.current = found
        currentSelected.current = index
        setMatches(found)
        setSelected(index)
        setComplete(scanComplete)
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
    refresh.current?.schedule()
  }, [liveChange])
  function move(delta: number) {
    if (!matches.length) return
    const index = (selected + delta + matches.length) % matches.length
    currentSelected.current = index
    setSelected(index)
    onFind(matches[index]!)
  }
  return (
    <div
      className={styles.bar}
      role="search"
      aria-label="Find in task"
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault()
          event.stopPropagation()
          onClose()
        } else if (event.key === 'Enter') {
          event.preventDefault()
          move(event.shiftKey ? -1 : 1)
        }
      }}
    >
      <Input
        autoFocus
        className={styles.input}
        aria-label="Find in task"
        placeholder="Find in task…"
        value={query}
        onValueChange={setQuery}
      />
      <span className={styles.count} role="status">
        {error ??
          (!query
            ? ''
            : loading && !matches.length
              ? 'Searching…'
              : !matches.length
                ? 'No results'
                : `${selected + 1} of ${matches.length}${complete ? '' : '+'}`)}
      </span>
      <button
        type="button"
        className={styles.button}
        aria-label="Previous match"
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
        aria-label="Next match"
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
      <button type="button" className={styles.button} aria-label="Close search" onClick={onClose}>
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
