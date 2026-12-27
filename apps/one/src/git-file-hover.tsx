import { reviewLanguages } from './git-attributes'
import { diffText } from './diff-code-row'
import type { WakuClient } from '@waku/client'
import { VirtualList } from 'one/ui'
import { createPortal } from 'react-dom'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { FileTypeIcon } from './file-type-icon-view'
import { collapseReviewContext, type ReviewRow } from './git-review-context'
import { parseGitReviewDiff } from './git-review-diff'
import { readSelectedFileReview } from './workspace-review-data'
import styles from './git-file-hover.style'

/** Hover uses its own bounded view and never changes the selected review. */
export function GitFileHover({
  client,
  cwd,
  path,
  staged,
  additions,
  deletions,
  revision,
  loadDiff,
  children,
}: {
  client: WakuClient
  cwd: string
  path: string
  staged?: boolean
  additions: number
  deletions: number
  revision?: number
  loadDiff?: (path: string) => Promise<{ patch: string; completeContext: boolean }>
  children: ReactNode
}) {
  const row = useRef<HTMLDivElement>(null)
  const card = useRef<HTMLDivElement>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const opened = useRef(false)
  const [active, setActive] = useState(false)
  const [position, setPosition] = useState<{ left: number; top?: number; bottom?: number; width: number } | null>(
    null,
  )
  const [result, setResult] = useState<{
    client: WakuClient
    cwd: string
    path: string
    staged?: boolean
    revision?: number
    loadDiff?: typeof loadDiff
    rows: ReviewRow[]
    error: string | null
    raw?: string
  } | null>(null)
  function cancelTimer() {
    if (timer.current !== null) clearTimeout(timer.current)
    timer.current = null
  }
  function close() {
    cancelTimer()
    opened.current = false
    setActive(false)
    setPosition(null)
  }
  function enter() {
    cancelTimer()
    setActive(true)
    if (opened.current) return
    timer.current = setTimeout(() => {
      timer.current = null
      const bounds = row.current?.getBoundingClientRect()
      const panel = row.current?.closest('aside')?.getBoundingClientRect()
      if (!bounds || (!panel && !loadDiff)) return
      const width = loadDiff
        ? Math.min(560, bounds.width, window.innerWidth - 16)
        : Math.min(560, Math.max(240, window.innerWidth - panel!.width - 24))
      opened.current = true
      if (loadDiff) {
        const below = window.innerHeight - bounds.bottom
        const edge = below >= 376 || below >= bounds.top
          ? { top: bounds.bottom }
          : { bottom: window.innerHeight - bounds.top }
        setPosition({ left: Math.max(8, bounds.right - width), width, ...edge })
      } else if (panel) {
        setPosition({ left: Math.max(8, panel.left - width + 8), width,
          top: Math.max(8, Math.min(bounds.top, window.innerHeight - 376)) })
      }
    }, 350)
  }
  function leave() {
    cancelTimer()
    if (!opened.current) {
      setActive(false)
      return
    }
    timer.current = setTimeout(close, 150)
  }
  useEffect(() => () => cancelTimer(), [])
  const shouldLoad = loadDiff ? position !== null : active
  useEffect(() => {
    if (!shouldLoad) return
    let current = true
    setResult(null)
    void (async () => {
      try {
        const data = await (loadDiff ? loadDiff(path) : readSelectedFileReview(client, cwd, {
          path,
          source: staged ? 'staged' : 'unstaged',
        }))
        const languages = await reviewLanguages(client, cwd, [path], () => current)
        if (!current) return
        const lines = await parseGitReviewDiff(data.patch, () => current, path, languages.get(path))
        if (!current || !lines) return
        if (!lines.length && data.patch) {
          setResult({ client, cwd, path, staged, revision, loadDiff, rows: [], error: null, raw: data.patch })
          return
        }
        const rows = await collapseReviewContext(lines, data.completeContext, () => current)
        if (current && rows) setResult({ client, cwd, path, staged, revision, loadDiff, rows, error: null })
      } catch (cause) {
        if (current)
          setResult({
            client,
            cwd,
            path,
            staged,
            revision,
            loadDiff,
            rows: [],
            error: cause instanceof Error ? cause.message : 'Could not load changes.',
          })
      }
    })()
    return () => {
      current = false
    }
  }, [shouldLoad, client, cwd, path, staged, revision, loadDiff])
  useEffect(() => {
    if (!position) return
    const scrolled = (event: Event) => {
      if (card.current?.contains(event.target as Node)) return
      close()
    }
    window.addEventListener('scroll', scrolled, true)
    window.addEventListener('resize', close)
    return () => {
      window.removeEventListener('scroll', scrolled, true)
      window.removeEventListener('resize', close)
    }
  }, [position])
  const shown =
    result?.client === client &&
    result.cwd === cwd &&
    result.path === path &&
    result.staged === staged &&
    result.revision === revision &&
    result.loadDiff === loadDiff
      ? result
      : null
  const popup =
    position &&
    document.body &&
    createPortal(
      <div
        ref={card}
        className={styles.card}
        style={position}
        onPointerEnter={enter}
        onPointerLeave={leave}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => event.stopPropagation()}
      >
        <div className={styles.header}>
          <FileTypeIcon name={path.split('/').at(-1) ?? path} />
          <span className={styles.path}>{path}</span>
          <span className={styles.additions}>+{additions}</span>
          <span className={styles.deletions}>-{deletions}</span>
        </div>
        {!shown ? (
          <div role="status" className={styles.status}>
            Loading changes…
          </div>
        ) : shown.error ? (
          <div role="status" className={styles.status}>
            {shown.error}
          </div>
        ) : shown.raw ? (
          <pre className={styles.raw}>{shown.raw}</pre>
        ) : !shown.rows.length ? (
          <div className={styles.status}>No changes</div>
        ) : (
          <div className={styles.list} style={{ height: Math.min(330, shown.rows.length * 18) }}>
            <VirtualList
              style={{ height: '100%' }}
              items={shown.rows}
              itemKey={(item) => item.key}
              estimatedRowHeight={18}
              renderItem={(item) =>
                item.kind === 'gap' ? (
                  <div className={styles.gap}>
                    {item.missing ?? item.end - item.start} unmodified lines
                  </div>
                ) : (
                  <div
                    className={`${styles.line} ${item.line.kind === 'add' ? styles.added : item.line.kind === 'remove' ? styles.removed : ''}`}
                  >
                    <span className={styles.gutter}>
                      {item.line.newLine ?? item.line.oldLine ?? ''}
                    </span>
                    <span>{diffText(item.line)}</span>
                  </div>
                )
              }
            />
          </div>
        )}
      </div>,
      document.body,
    )
  return (
    <div
      ref={row}
      className={styles.row}
      onPointerEnter={(event) => {
        if (event.pointerType === 'mouse') enter()
      }}
      onPointerLeave={leave}
      onClick={loadDiff ? close : undefined}
    >
      {children}
      {popup}
    </div>
  )
}
