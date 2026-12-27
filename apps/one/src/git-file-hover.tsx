import { DesktopLanguage, desktopText } from './desktop-language'
import { reviewLanguages } from './git-attributes'
import { DiffCodeRow } from './diff-code-row'
import { ReviewFileLink } from './git-review-links'
import { DiffBreak } from './activity-diff'
import { hiddenDiffNote } from './diff-presentation'
import { previewLayout, previewRowLimit, quietDelay } from './git-preview-layout'
import type { WakuClient } from '@waku/client'
import { VirtualList } from 'one/ui'
import { createPortal } from 'react-dom'
import { useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { FileTypeIcon } from './file-type-icon-view'
import { collapseReviewContext, type ReviewRow } from './git-review-context'
import { parseGitReviewDiff } from './git-review-diff'
import { readSelectedFileReview } from './workspace-review-data'
import styles from './git-file-hover.style'

type PreviewItem = ReviewRow | { kind: 'note'; key: string; text: string }

function previewRow(item: PreviewItem) {
  if (item.kind === 'note') return <div className={styles.note}>{item.text}</div>
  if (item.kind === 'gap')
    return <DiffBreak key={item.key} count={item.missing ?? item.end - item.start} />
  if (item.line.kind === 'hunk') return <DiffBreak key={item.key} label={item.line.text} />
  return <DiffCodeRow key={item.key} line={item.line} markerFallback />
}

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
  lastScroll,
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
  lastScroll?: { current: number }
  children: ReactNode | ((dismiss: () => void) => ReactNode)
}) {
  const locale = useContext(DesktopLanguage)
  const row = useRef<HTMLDivElement>(null)
  const card = useRef<HTMLDivElement>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const opened = useRef(false)
  const menuOpen = useRef(false)
  const hovered = useRef(false)
  const [active, setActive] = useState(false)
  const [layout, setLayout] = useState<ReturnType<typeof previewLayout> | null>(null)
  const position = layout?.position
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
    menuOpen.current = false
    setActive(false)
    setLayout(null)
  }
  function enter() {
    hovered.current = true
    cancelTimer()
    setActive(true)
    if (opened.current) return
    timer.current = setTimeout(function show() {
      const delay = quietDelay(lastScroll?.current, Date.now())
      if (delay) {
        timer.current = setTimeout(show, delay)
        return
      }
      timer.current = null
      const bounds = row.current?.getBoundingClientRect()
      const panel = row.current?.closest('aside')?.getBoundingClientRect()
      if (!bounds || (!panel && !loadDiff)) return
      opened.current = true
      setLayout(
        previewLayout(
          bounds,
          { width: window.innerWidth, height: window.innerHeight },
          loadDiff ? undefined : panel,
        ),
      )
    }, 350)
  }
  function leave() {
    hovered.current = false
    if (menuOpen.current) return
    cancelTimer()
    if (!opened.current) {
      setActive(false)
      return
    }
    timer.current = setTimeout(close, 150)
  }
  useEffect(() => () => cancelTimer(), [])
  const shouldLoad = loadDiff ? layout !== null : active
  useEffect(() => {
    if (!shouldLoad) return
    let current = true
    setResult(null)
    void (async () => {
      try {
        const data = await (loadDiff
          ? loadDiff(path)
          : readSelectedFileReview(client, cwd, {
              path,
              source: staged ? 'staged' : 'unstaged',
            }))
        const languages = await reviewLanguages(client, cwd, [path], () => current)
        if (!current) return
        const lines = await parseGitReviewDiff(data.patch, () => current, path, languages.get(path))
        if (!current || !lines) return
        if (!lines.length && data.patch && !loadDiff) {
          setResult({
            client,
            cwd,
            path,
            staged,
            revision,
            loadDiff,
            rows: [],
            error: null,
            raw: data.patch,
          })
          return
        }
        const rows = await collapseReviewContext(lines, data.completeContext, () => current)
        if (current && rows)
          setResult({ client, cwd, path, staged, revision, loadDiff, rows, error: null })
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
  const items: PreviewItem[] = shown?.rows ?? []
  const note = loadDiff ? hiddenDiffNote(items.length - previewRowLimit, locale) : null
  const visible: PreviewItem[] = note
    ? [...items.slice(0, previewRowLimit), { kind: 'note', key: 'overflow', text: note }]
    : items
  const maxHeight = (layout?.maxBody ?? 360) - 12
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
        <div className={loadDiff ? styles.turnHeader : styles.header}>
          {loadDiff ? (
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
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M9 12h6m-3-3v6m-3 3h6" />
            </svg>
          ) : (
            <FileTypeIcon name={path.split('/').at(-1) ?? path} size={13} />
          )}
          {loadDiff ? (
            <ReviewFileLink
              file={{ path, label: path }}
              onMenuChange={(open) => {
                menuOpen.current = open
                if (open) cancelTimer()
                else if (!hovered.current) leave()
              }}
            />
          ) : (
            <span className={styles.path}>{path}</span>
          )}
          <span className={styles.additions}>+{additions}</span>
          <span className={styles.deletions}>-{deletions}</span>
        </div>
        {!shown ? (
          <div role="status" className={styles.status}>
            {desktopText(locale, 'diff.loading')}
          </div>
        ) : shown.error ? (
          <div role="status" className={styles.status}>
            {shown.error}
          </div>
        ) : shown.raw ? (
          <pre className={styles.raw} style={{ maxHeight }}>
            {shown.raw}
          </pre>
        ) : !shown.rows.length ? (
          <div className={styles.status}>{desktopText(locale, 'diff.no_changes')}</div>
        ) : (
          <div className={styles.body}>
            {visible.length * 20 < maxHeight ? (
              <div className={styles.list} style={{ maxHeight }}>
                {visible.map(previewRow)}
              </div>
            ) : (
              <VirtualList
                style={{ height: maxHeight }}
                items={visible}
                itemKey={(item) => item.key}
                estimatedRowHeight={20}
                renderItem={previewRow}
              />
            )}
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
      {typeof children === 'function' ? children(close) : children}
      {popup}
    </div>
  )
}
