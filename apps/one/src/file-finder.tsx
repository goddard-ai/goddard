import type { FileEntry, WakuClient } from '@waku/client'
import { Input } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { fileFinderTarget, rankFileFinderResults } from './file-finder-search'
import { splitFilePosition } from './file-position'
import type { GitFileTarget } from './git-file-content'
import styles from './file-finder.style'

export function FileFinder({
  client,
  root,
  previousFocus,
  canRestoreFocus,
  onClose,
  onSelect,
}: {
  client: WakuClient
  root: string
  previousFocus: HTMLElement | null
  canRestoreFocus: () => boolean
  onClose: () => void
  onSelect: (target: GitFileTarget) => void
}) {
  const [entries, setEntries] = useState<FileEntry[]>([])
  const [repository, setRepository] = useState<string | null>(null)
  const [results, setResults] = useState<FileEntry[]>([])
  const [ranked, setRanked] = useState<{ entries: FileEntry[]; query: string } | null>(null)
  const [query, setQuery] = useState('')
  const parsed = splitFilePosition(query)
  const [selected, setSelected] = useState(0)
  const [loading, setLoading] = useState(true)
  const [ranking, setRanking] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const restoreFocus = useRef(true)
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
    setError(null)
    void (async () => {
      const identity = await client.request({
        type: 'workspace',
        operation: { type: 'inspectBranchMetadata', cwd: root, identity_only: true },
      })
      if (!active) return null
      if (identity.type !== 'workspace' || identity.result.type !== 'branchMetadata')
        throw new Error('Could not find the workspace.')
      const repository = identity.result.snapshot?.repository ?? null
      const response = await client.request({
        type: 'workspace',
        operation: {
          type: 'listProjectFiles',
          root,
          cap: 50_000,
          listing: { kind: 'workingTree' },
        },
      })
      return { response, repository }
    })()
      .then((result) => {
        if (!active || !result) return
        const { response, repository } = result
        if (response.type !== 'workspace' || response.result.type !== 'projectFiles')
          throw new Error('Could not list project files.')
        setRepository(repository)
        setEntries(response.result.entries)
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
  }, [client, root])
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
  const index = Math.min(selected, Math.max(0, visible.length - 1))
  useEffect(() => {
    if (ranked?.entries === entries && ranked.query === parsed.path && results.length)
      rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, ranked, entries, parsed.path, results.length])
  function select(position: number) {
    const item = visible[position]
    if (item) {
      restoreFocus.current = false
      const target = fileFinderTarget(root, repository, item.path)
      if (parsed.line !== undefined)
        target.position = { line: parsed.line, column: parsed.column ?? 1, id: crypto.randomUUID() }
      onSelect(target)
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
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault()
            if (visible.length)
              setSelected(
                (index + (event.key === 'ArrowDown' ? 1 : visible.length - 1)) % visible.length,
              )
          } else if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
            event.preventDefault()
            select(index)
          }
        }}
      >
        <Input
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
                  <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z" />
                  <path d="M14 2v6h6" />
                </svg>
                <span className={styles.name}>{name}</span>
                {parent && <span className={styles.parent}>{parent}</span>}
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
