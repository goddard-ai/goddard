import type { AgentSession, FileEntry, WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  fileFinderMatchRanges,
  fileFinderPreviewTarget,
  rankFileFinderResults,
} from './file-finder-search'
import { readFileFinderWorkspace } from './file-finder-data'
import { fileFinderSelection } from './file-finder-navigation'
import { transcriptFinderLinks } from './file-finder-links'
import { splitFilePosition } from './file-position'
import type { GitFileTarget } from './git-file-content'
import styles from './file-finder.style'
import { FileTypeIcon } from './file-type-icon-view'

function highlightedSegment(
  path: string,
  start: number,
  end: number,
  ranges: readonly [number, number][],
): ReactNode[] {
  const parts: ReactNode[] = []
  let cursor = start
  for (const [rangeStart, rangeEnd] of ranges) {
    const from = Math.max(start, rangeStart)
    const to = Math.min(end, rangeEnd)
    if (from >= to) continue
    if (cursor < from) parts.push(path.slice(cursor, from))
    parts.push(
      <span key={from} className={styles.match}>
        {path.slice(from, to)}
      </span>,
    )
    cursor = to
  }
  if (cursor < end) parts.push(path.slice(cursor, end))
  return parts
}

export function FileFinder({
  client,
  root,
  baseRef,
  task,
  previousFocus,
  canRestoreFocus,
  onClose,
  onSelect,
}: {
  client: WakuClient
  root: string
  /** Undefined means a checkout; null means the default base of a planned worktree. */
  baseRef?: string | null
  task: AgentSession | null
  previousFocus: HTMLElement | null
  canRestoreFocus: () => boolean
  onClose: () => void
  onSelect: (target: GitFileTarget, repository: string | null) => void
}) {
  const [entries, setEntries] = useState<FileEntry[]>([])
  const [repository, setRepository] = useState<string | null>(null)
  const [plannedRef, setPlannedRef] = useState<string>()
  const [linkedPaths, setLinkedPaths] = useState<readonly string[]>([])
  const [results, setResults] = useState<FileEntry[]>([])
  const [ranked, setRanked] = useState<{ entries: FileEntry[]; query: string } | null>(null)
  const [query, setQuery] = useState('')
  const parsed = splitFilePosition(query)
  const [selected, setSelected] = useState(0)
  const [loading, setLoading] = useState(true)
  const [ranking, setRanking] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const restoreFocus = useRef(true)
  const initialTask = useRef(task)
  const input = useRef<HTMLInputElement>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  useEffect(() => {
    return () => {
      if (restoreFocus.current && canRestoreFocus()) previousFocus?.focus()
    }
  }, [])
  useEffect(() => {
    let active = true
    setLoading(true)
    setEntries([])
    setPlannedRef(undefined)
    setLinkedPaths([])
    setError(null)
    void (async () => {
      let links: string[] = []
      if (baseRef !== undefined && initialTask.current) {
        let snapshot = initialTask.current
        if (snapshot.detail_loaded === false) {
          try {
            const response = await client.request({
              type: 'hydrateSession',
              sessionId: snapshot.id,
            })
            if (response.type === 'session' && response.session?.id === snapshot.id)
              snapshot = response.session
          } catch {
            // A failed hydration still leaves the base tree usable.
          }
        }
        const found = await transcriptFinderLinks(snapshot, root, () => active)
        if (!active || !found) return null
        links = found
      }
      const result = await readFileFinderWorkspace(client, root, baseRef, () => active, links)
      return result && { ...result, linkedPaths: links }
    })()
      .then((result) => {
        if (!active || !result) return
        setRepository(result.repository)
        setPlannedRef(result.plannedRef)
        setLinkedPaths(result.linkedPaths)
        setEntries(result.entries)
      })
      .catch((cause) => {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not list project files.')
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [client, root, baseRef])
  useEffect(() => {
    let active = true
    setRanking(true)
    setResults([])
    setSelected(0)
    void rankFileFinderResults(entries, parsed.path, () => active)
      .then((found) => {
        if (active && found) {
          setResults(found)
          setRanked({ entries, query: parsed.path })
        }
      })
      .finally(() => {
        if (active) setRanking(false)
      })
    return () => {
      active = false
    }
  }, [entries, parsed.path])
  const visible = ranked?.entries === entries && ranked.query === parsed.path ? results : []
  const highlights = useMemo(
    () =>
      ranked?.entries === entries && ranked.query === parsed.path
        ? results.map((entry) => fileFinderMatchRanges(entry.path, parsed.path))
        : [],
    [ranked, entries, results, parsed.path],
  )
  const index = Math.min(selected, Math.max(0, visible.length - 1))
  useEffect(() => {
    if (ranked?.entries === entries && ranked.query === parsed.path && results.length)
      rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, ranked, entries, parsed.path, results.length])
  function select(position: number) {
    const item = visible[position]
    if (item) {
      const target = fileFinderPreviewTarget(
        root,
        repository,
        item.path,
        baseRef,
        plannedRef,
        linkedPaths.includes(item.path),
      )
      if (!target) {
        setError('Could not open this file from the planned worktree base.')
        return
      }
      restoreFocus.current = false
      if (parsed.line !== undefined)
        target.position = { line: parsed.line, column: parsed.column ?? 1, id: crypto.randomUUID() }
      onSelect(target, repository)
    }
  }
  return (
    <div className={styles.overlay} onClick={onClose}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label="Find file"
        className={styles.dialog}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault()
            event.stopPropagation()
            onClose()
          } else if (
            event.target === input.current ||
            event.key === 'ArrowDown' ||
            event.key === 'ArrowUp'
          ) {
            const next = fileFinderSelection(
              {
                key: event.key,
                ctrlKey: event.ctrlKey,
                metaKey: event.metaKey,
                altKey: event.altKey,
                shiftKey: event.shiftKey,
                isComposing: event.nativeEvent.isComposing,
              },
              index,
              visible.length,
            )
            if (next !== null) {
              event.preventDefault()
              event.stopPropagation()
              setSelected(next)
            } else if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
              event.preventDefault()
              select(index)
            }
          } else if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
            event.preventDefault()
            select(index)
          }
        }}
      >
        <Input
          ref={input}
          autoFocus
          className={styles.input}
          aria-label="Find file"
          placeholder="Find a file…"
          value={query}
          onValueChange={setQuery}
        />
        <div role="listbox" aria-label="Files" className={styles.list}>
          {visible.map((entry, position) => {
            const separator = entry.path.lastIndexOf('/')
            const name = entry.path.slice(separator + 1)
            const parent = separator < 0 ? '' : entry.path.slice(0, separator)
            return (
              <button
                ref={(element) => {
                  rows.current[position] = element
                }}
                type="button"
                role="option"
                aria-selected={position === index}
                className={styles.row}
                key={entry.path}
                onMouseEnter={() => setSelected(position)}
                onClick={() => select(position)}
              >
                <FileTypeIcon name={name} />
                <span className={styles.name}>
                  {highlightedSegment(
                    entry.path,
                    separator + 1,
                    entry.path.length,
                    highlights[position]!,
                  )}
                </span>
                {parent && (
                  <span className={styles.parent}>
                    {highlightedSegment(entry.path, 0, separator, highlights[position]!)}
                  </span>
                )}
              </button>
            )
          })}
          {(loading || ranking) && (
            <div className={styles.empty} role="status">
              Searching…
            </div>
          )}
          {error && (
            <div className={styles.empty} role="alert">
              {error}
            </div>
          )}
          {!visible.length && !loading && !ranking && !error && (
            <div className={styles.empty}>No matching files</div>
          )}
        </div>
      </section>
    </div>
  )
}
