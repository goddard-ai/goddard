import { useEffect, useRef, useState, type RefObject } from 'react'
import type { FileEntry, WakuClient } from '@waku/client'
import type { CompactTarget } from './compact-context'
import { readFileFinderWorkspace } from './file-finder-data'
import { transcriptFinderLinks } from './file-finder-links'
import { fileFinderMatchRanges } from './file-finder-search'
import { FileTypeIcon } from './file-type-icon-view'
import { commandKey } from './composer-commands'
import {
  fileMentionTrigger,
  insertFileMention,
  rankFileMentions,
} from './composer-file-picker-data'
import styles from './composer-file-picker.style'

export type FileMentionTarget = Pick<CompactTarget, 'task' | 'client' | 'cwd' | 'draft' | 'current'>

function highlighted(
  path: string,
  start: number,
  end: number,
  ranges: readonly [number, number][],
) {
  const parts = []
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

export function useFileMentionPicker(
  target: FileMentionTarget | null,
  input: RefObject<HTMLElement | null>,
  text: string,
  accept: (replacement: { text: string; cursor: number }) => void,
) {
  const [focused, setFocused] = useState(false)
  const [selection, setSelection] = useState<{ text: string; cursor: number } | null>(null)
  const [highlight, setHighlight] = useState(0)
  const [dismissed, setDismissed] = useState(false)
  const [catalog, setCatalog] = useState<{
    scope: string
    client: WakuClient
    entries: FileEntry[]
  } | null>(null)
  const [ranked, setRanked] = useState<{
    entries: FileEntry[]
    query: string
    results: FileEntry[]
  } | null>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  function trackCursor() {
    const field = input.current as HTMLTextAreaElement | null
    if (field && typeof field.value === 'string')
      setSelection({ text: field.value, cursor: field.selectionStart ?? field.value.length })
  }
  const trigger =
    focused && target
      ? fileMentionTrigger(text, selection?.text === text ? selection.cursor : text.length)
      : null
  const workspace = target?.task.workspace
  const base = workspace?.kind === 'newWorktree' ? (workspace.baseBranch ?? null) : undefined
  const scope =
    target && trigger
      ? JSON.stringify([target.task.id, target.task.project_id, target.cwd, workspace ?? null])
      : null
  useEffect(() => {
    setHighlight(0)
    setDismissed(false)
  }, [scope, trigger?.start, trigger?.query])
  useEffect(() => {
    setCatalog(null)
    if (!scope || !target || !target.current()) return
    let active = true
    const current = () => active && target.current() && target.client.connected
    void (async () => {
      let linked: string[] = []
      if (base !== undefined && !target.draft) {
        let task = target.task
        if (task.detail_loaded === false) {
          try {
            const response = await target.client.request({
              type: 'hydrateSession',
              sessionId: task.id,
            })
            if (response.type === 'session' && response.session?.id === task.id)
              task = response.session
          } catch {
            /* The base tree is still usable without transcript links. */
          }
        }
        if (!current()) return null
        linked = (await transcriptFinderLinks(task, target.cwd, current)) ?? []
      }
      return readFileFinderWorkspace(target.client, target.cwd, base, current, linked)
    })().then(
      (result) => {
        if (current() && result)
          setCatalog({ scope, client: target.client, entries: result.entries })
      },
      () => {
        if (current()) setCatalog({ scope, client: target.client, entries: [] })
      },
    )
    return () => {
      active = false
    }
  }, [scope, target?.client])
  const entries =
    catalog?.scope === scope && catalog.client === target?.client ? catalog.entries : null
  useEffect(() => {
    setRanked(null)
    if (!entries || !trigger) return
    let active = true
    const query = trigger.query
    void rankFileMentions(entries, query, () => active).then((results) => {
      if (active && results) setRanked({ entries, query, results })
    })
    return () => {
      active = false
    }
  }, [entries, trigger?.query])
  const matches =
    entries && ranked?.entries === entries && ranked.query === trigger?.query
      ? ranked.results
      : null
  const index = Math.min(highlight, Math.max(0, (matches?.length ?? 0) - 1))
  const visible = !!trigger && !dismissed && (!matches || matches.length > 0)
  useEffect(() => {
    if (visible) rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [visible, index, matches])
  function choose(entry: FileEntry) {
    if (!trigger || !target?.current()) return
    setDismissed(true)
    accept(insertFileMention(text, trigger, entry.path))
  }
  function handleKey(
    event: Pick<
      KeyboardEvent,
      | 'key'
      | 'metaKey'
      | 'ctrlKey'
      | 'altKey'
      | 'shiftKey'
      | 'preventDefault'
      | 'stopPropagation'
      | 'repeat'
    > & { nativeEvent: { isComposing?: boolean } },
  ) {
    if (
      !visible ||
      event.nativeEvent.isComposing ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey ||
      event.shiftKey
    )
      return false
    const action = commandKey(event.key, index, matches?.length ?? 0)
    if (action === null) return false
    event.preventDefault()
    event.stopPropagation()
    if (typeof action === 'number') setHighlight(action)
    else if (action === 'dismiss') setDismissed(true)
    else if (!event.repeat && matches?.[index]) choose(matches[index]!)
    return true
  }
  const popup =
    visible && trigger ? (
      <div
        role="listbox"
        aria-label="Files"
        className={styles.popup}
        onMouseDown={(event) => event.preventDefault()}
      >
        {!matches && (
          <div className={styles.row} role="status">
            Loading suggestions…
          </div>
        )}
        {matches?.map((entry, i) => {
          const trimmed = entry.path.replace(/\/$/, '')
          const start = trimmed.lastIndexOf('/') + 1
          const name = entry.path.slice(start)
          const parent = entry.path.slice(0, Math.max(0, start - 1))
          const ranges = fileFinderMatchRanges(entry.path, trigger.query)
          return (
            <button
              type="button"
              tabIndex={-1}
              role="option"
              aria-selected={index === i}
              key={entry.path}
              ref={(element) => {
                rows.current[i] = element
              }}
              className={styles.row}
              onClick={() => choose(entry)}
            >
              {entry.is_dir ? (
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  aria-hidden="true"
                >
                  <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-8l-2-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2z" />
                </svg>
              ) : (
                <FileTypeIcon name={name} size={13} />
              )}
              <span className={styles.name}>
                {highlighted(entry.path, start, entry.path.length, ranges)}
              </span>
              {parent && (
                <span className={styles.description}>
                  {highlighted(entry.path, 0, start - 1, ranges)}
                </span>
              )}
            </button>
          )
        })}
      </div>
    ) : null
  return {
    popup,
    handleKey,
    trackCursor,
    onFocus: () => {
      setFocused(true)
      trackCursor()
    },
    onBlur: () => setFocused(false),
  }
}
