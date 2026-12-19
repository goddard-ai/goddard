import { createButton } from 'onyxia/pandacss'
import { VirtualList } from 'one/ui'
import { useEffect, useState } from 'react'
import type { DiffLine } from './diff-presentation'
import {
  collapseReviewContext,
  expandReviewGap,
  type ExpansionDirection,
  type ReviewGap,
  type ReviewRow,
} from './git-review-context'
import { parseGitReviewDiff } from './git-review-diff'
import type { ReviewChange } from './workspace-review-data'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './git-file-diff.style'

const GapButton = createButton(() => styles.gapButton)
const GapLabel = createButton(() => styles.gapLabel)

type ReviewResult = {
  patch: string
  completeContext: boolean
  lines: DiffLine[]
  rows: ReviewRow[]
}

export function GitFileDiff({
  path,
  patch,
  completeContext,
  change,
}: {
  path: string
  patch: string
  completeContext: boolean
  change?: ReviewChange
}) {
  const [showRaw, setShowRaw] = useState(false)
  const [result, setResult] = useState<ReviewResult | null>(null)
  useEffect(() => {
    let active = true
    void (async () => {
      const lines = await parseGitReviewDiff(patch, () => active)
      if (!active || !lines) return
      const rows = await collapseReviewContext(lines, completeContext, () => active)
      if (active && rows) setResult({ patch, completeContext, lines, rows })
    })()
    return () => {
      active = false
    }
  }, [patch, completeContext])
  if (!patch) return <p>No text diff available.</p>
  const current =
    result?.patch === patch && result.completeContext === completeContext ? result : null
  function expand(gap: ReviewGap, direction: ExpansionDirection) {
    setResult((current) =>
      current?.patch === patch && current.completeContext === completeContext
        ? { ...current, rows: expandReviewGap(current.rows, current.lines, gap.key, direction) }
        : current,
    )
  }
  return (
    <div className={styles.panel}>
      <div className={styles.header}>
        <FileTypeIcon name={path.split('/').at(-1) ?? path} />
        <span className={styles.path}>{path}</span>
        {change?.additions != null && (
          <span className={styles.additions} aria-label={`${change.additions} additions`}>
            +{change.additions}
          </span>
        )}
        {change?.deletions != null && (
          <span className={styles.deletions} aria-label={`${change.deletions} deletions`}>
            −{change.deletions}
          </span>
        )}
      </div>
      <button type="button" onClick={() => setShowRaw((value) => !value)}>
        {showRaw ? 'Show formatted diff' : 'Show full diff'}
      </button>
      {showRaw || (current && !current.lines.length) ? (
        <pre className={styles.raw}>{patch}</pre>
      ) : !current ? (
        <p role="status">Loading diff…</p>
      ) : (
        <div className={styles.list} aria-label={`Changes in ${path}`}>
          <VirtualList
            key={path}
            style={styles.virtualList}
            items={current.rows}
            itemKey={(row) => row.key}
            estimatedRowHeight={18}
            renderItem={(row) => <DiffRow row={row} expand={expand} />}
          />
        </div>
      )}
    </div>
  )
}

export function DiffRow({
  row,
  openLine,
  expand,
}: {
  openLine?: () => void
  row: ReviewRow
  expand: (gap: ReviewGap, direction: ExpansionDirection) => void
}) {
  function gapControl(gap: ReviewGap, direction: ExpansionDirection) {
    const title =
      direction === 'start'
        ? 'Expand downward'
        : direction === 'end'
          ? 'Expand upward'
          : 'Expand context'
    return (
      <GapButton
        type="button"
        aria-label={title}
        onClick={(event) => expand(gap, event.shiftKey ? 'all' : direction)}
      >
        <svg
          width="11"
          height="11"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          {direction === 'start' ? (
            <path d="m6 9 6 6 6-6" />
          ) : direction === 'end' ? (
            <path d="m18 15-6-6-6 6" />
          ) : (
            <>
              <path d="m7 15 5 5 5-5" />
              <path d="m7 9 5-5 5 5" />
            </>
          )}
        </svg>
      </GapButton>
    )
  }
  if (row.kind === 'gap') {
    const count = row.missing ?? row.end - row.start
    const directions: ExpansionDirection[] =
      row.position === 'leading'
        ? ['end']
        : row.position === 'trailing'
          ? ['start']
          : count > 100
            ? ['start', 'end']
            : ['both']
    return (
      <div className={styles.gap}>
        <div className={styles.gapControls}>
          {!row.missing &&
            directions.map((direction) => (
              <span key={direction}>{gapControl(row, direction)}</span>
            ))}
        </div>
        {row.missing ? (
          <span className={styles.gapUnavailable}>
            {count} unmodified {count === 1 ? 'line' : 'lines'} unavailable
          </span>
        ) : (
          <GapLabel type="button" onClick={() => expand(row, 'all')}>
            {count} unmodified {count === 1 ? 'line' : 'lines'}
          </GapLabel>
        )}
      </div>
    )
  }
  const line = row.line
  return (
    <div
      role={openLine ? 'link' : undefined}
      tabIndex={openLine ? 0 : undefined}
      onClick={
        openLine
          ? (event) => {
              if (event.detail === 2) openLine()
            }
          : undefined
      }
      onKeyDown={
        openLine
          ? (event) => {
              if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                event.preventDefault()
                event.stopPropagation()
                openLine()
              }
            }
          : undefined
      }
      className={`${styles.row} ${line.kind === 'add' ? styles.added : line.kind === 'remove' ? styles.removed : ''}`}
    >
      <span className={styles.gutter} aria-hidden="true">
        {line.newLine ?? line.oldLine ?? ''}
      </span>
      <span
        className={styles.text}
        aria-label={
          line.kind === 'add'
            ? `Added: ${line.text}`
            : line.kind === 'remove'
              ? `Removed: ${line.text}`
              : undefined
        }
      >
        {line.text}
      </span>
    </div>
  )
}
