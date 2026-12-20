import { useEffect, useRef, useState, type RefObject } from 'react'
import { commandKey } from './composer-commands'
import type { FileMentionTarget } from './composer-file-picker'
import { fileFinderMatchRanges } from './file-finder-search'
import {
  insertWorkItemMention,
  rememberComposerWorkItems,
  searchComposerWorkItems,
  workItemMentionTrigger,
  type ComposerWorkItem,
} from './composer-work-items'
import styles from './composer-work-item-picker.style'

// These are the same icon paths as the existing desktop's GitHub badges.
function WorkItemIcon({ item }: { item: ComposerWorkItem }) {
  const color =
    item.state === 'open'
      ? styles.open
      : item.state === 'merged' || (item.kind === 'issue' && item.state === 'closed')
        ? styles.done
        : item.state === 'closed'
          ? styles.closed
          : styles.muted
  return (
    <svg
      className={`${styles.icon} ${color}`}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {item.kind === 'issue' ? (
        <>
          <circle cx="12" cy="12" r="10" />
          {item.state === 'open' ? (
            <circle cx="12" cy="12" r="1" />
          ) : item.state === 'notPlanned' ? (
            <path d="M4.929 4.929 19.07 19.071" />
          ) : (
            <path d="m16 9-5.5 5.5L8 12" />
          )}
        </>
      ) : (
        <>
          <circle cx="18" cy="18" r="3" />
          <circle cx="6" cy="6" r="3" />
          {item.state === 'merged' ? (
            <path d="M6 21V9a9 9 0 0 0 9 9" />
          ) : (
            <>
              <path d="M6 9v12" />
              {item.state === 'draft' ? (
                <>
                  <path d="M18 6V5" />
                  <path d="M18 11v-1" />
                </>
              ) : item.state === 'closed' ? (
                <>
                  <path d="m15.5 3.5 5 5" />
                  <path d="m15.5 8.5 5-5" />
                  <path d="M18 11.62V15" />
                </>
              ) : (
                <path d="M13 6h3a2 2 0 0 1 2 2v7" />
              )}
            </>
          )}
        </>
      )}
    </svg>
  )
}

function highlight(text: string, offset: number, query: string, candidate: string) {
  const ranges = fileFinderMatchRanges(candidate, query)
  const parts = []
  let cursor = 0
  for (const [start, end] of ranges) {
    const from = Math.max(0, start - offset)
    const to = Math.min(text.length, end - offset)
    if (from >= to) continue
    if (cursor < from) parts.push(text.slice(cursor, from))
    parts.push(
      <span className={styles.match} key={from}>
        {text.slice(from, to)}
      </span>,
    )
    cursor = to
  }
  if (cursor < text.length) parts.push(text.slice(cursor))
  return parts
}

export function useWorkItemMentionPicker(
  target: FileMentionTarget | null,
  input: RefObject<HTMLElement | null>,
  text: string,
  accept: (replacement: { text: string; cursor: number }) => void,
) {
  const [focused, setFocused] = useState(false)
  const [selection, setSelection] = useState<{ text: string; cursor: number } | null>(null)
  const [highlighted, setHighlighted] = useState(0)
  const [dismissed, setDismissed] = useState(false)
  const [results, setResults] = useState<{
    scope: string
    client: FileMentionTarget['client']
    query: string
    items: ComposerWorkItem[]
    hint: string | null
  } | null>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  function trackCursor() {
    const field = input.current as HTMLTextAreaElement | null
    if (field && typeof field.value === 'string')
      setSelection({ text: field.value, cursor: field.selectionStart ?? field.value.length })
  }
  const trigger =
    focused && target
      ? workItemMentionTrigger(text, selection?.text === text ? selection.cursor : text.length)
      : null
  const scope =
    target && trigger
      ? JSON.stringify([
          target.task.id,
          target.task.project_id,
          target.cwd,
          target.task.workspace ?? null,
        ])
      : null
  useEffect(() => {
    setHighlighted(0)
    setDismissed(false)
  }, [scope, trigger?.start, trigger?.query])
  useEffect(() => {
    if (!target || !scope || !trigger || !target.current()) return
    let active = true
    const current = () => active && target.current() && target.client.connected
    const query = trigger.query
    const timer = setTimeout(() => {
      void searchComposerWorkItems(target.client, target.cwd, query, current).then((result) => {
        if (!result || !current()) return
        rememberComposerWorkItems(target.client, target.task, target.cwd, result.known)
        const hint = result.hasRepo
          ? null
          : result.availability === 'missingCli'
            ? 'Install GitHub CLI to search issues and pull requests.'
            : result.availability === 'unauthenticated'
              ? 'Sign in to GitHub CLI to search issues and pull requests.'
              : result.availability === 'ready'
                ? 'This project is not a GitHub repository.'
                : 'GitHub is unavailable.'
        setResults({ scope, client: target.client, query, items: result.items, hint })
      })
    }, 220)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [scope, target?.client, trigger?.query])
  const result =
    results?.scope === scope &&
    results.client === target?.client &&
    results.query === trigger?.query
      ? results
      : null
  const index = Math.min(highlighted, Math.max(0, (result?.items.length ?? 0) - 1))
  const visible = !!trigger && !dismissed && (!result || result.items.length > 0 || !!result.hint)
  useEffect(() => {
    if (visible) rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [visible, index, result])
  function choose(item: ComposerWorkItem) {
    if (!trigger || !target?.current()) return
    setDismissed(true)
    accept(insertWorkItemMention(text, trigger, item.number))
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
    const action = commandKey(event.key, index, result?.items.length ?? 0)
    if (action === null) return false
    event.preventDefault()
    event.stopPropagation()
    if (typeof action === 'number') setHighlighted(action)
    else if (action === 'dismiss') setDismissed(true)
    else if (!event.repeat && result?.items[index]) choose(result.items[index]!)
    return true
  }
  const popup =
    visible && trigger ? (
      <div
        role="listbox"
        aria-label="GitHub issues and pull requests"
        className={styles.popup}
        onMouseDown={(event) => event.preventDefault()}
      >
        {!result && (
          <div className={styles.row} role="status">
            Loading suggestions…
          </div>
        )}
        {result?.hint && (
          <div className={styles.row} role="status">
            {result.hint}
          </div>
        )}
        {result?.items.map((item, i) => {
          const number = `#${item.number}`
          const candidate = `${number} ${item.title}`
          return (
            <button
              type="button"
              tabIndex={-1}
              role="option"
              aria-selected={index === i}
              aria-label={`${item.kind === 'issue' ? 'Issue' : 'Pull request'} ${item.state}, ${number}, ${item.title}`}
              key={item.number}
              ref={(element) => {
                rows.current[i] = element
              }}
              className={styles.row}
              onClick={() => choose(item)}
            >
              <WorkItemIcon item={item} />
              <span className={styles.number}>
                {highlight(number, 0, trigger.query, candidate)}
              </span>
              <span className={styles.title}>
                {highlight(item.title, number.length + 1, trigger.query, candidate)}
              </span>
              {item.author && <span>@{item.author}</span>}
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
