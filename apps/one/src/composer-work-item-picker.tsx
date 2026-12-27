import { useEffect, useRef, useState, type RefObject } from 'react'
import { commandKey } from './composer-commands'
import type { FileMentionTarget } from './composer-file-picker'
import { fileFinderMatchRanges } from './file-finder-search'
import {
  insertWorkItemMention,
  composerWorkItemRevision,
  rememberComposerWorkItems,
  searchComposerWorkItems,
  workItemMentionTrigger,
  type ComposerWorkItem,
} from './composer-work-items'
import styles from './composer-work-item-picker.style'
import { WorkItemIcon } from './work-item-icon'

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
    if (!target) {
      setResults(null)
      return
    }
    if (!scope || !trigger || !target.current()) return
    let active = true
    const current = () => active && composerWorkItemRevision.enabled && target.current() && target.client.connected
    const query = trigger.query
    const timer = setTimeout(() => {
      void searchComposerWorkItems(target.client, target.cwd, query, current).then((result) => {
        if (!result || !current()) return
        rememberComposerWorkItems(target.client, target.cwd, result.known)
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
