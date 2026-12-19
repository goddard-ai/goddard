import { ReviewFileLink } from './git-review-links'
import { createButton } from 'onyxia/pandacss'
import { VirtualList } from 'one/ui'
import { useEffect, useState, useRef, useMemo } from 'react'
import type { VirtualListHandle } from 'one'
import { type ExpansionDirection, type ReviewGap, type ReviewRow } from './git-review-context'
import {
  expandDiffFile,
  diffFilePage,
  diffStack,
  preparePagedDiffFile,
  prepareDiffFiles,
  stickyFile,
  type DiffFile,
} from './git-diff-stack'
import type { ReviewFile } from './workspace-review-data'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './git-file-diff.style'

const GapButton = createButton(() => styles.gapButton)
const GapLabel = createButton(() => styles.gapLabel)
const PageButton = createButton(() => styles.pageButton)

function FileHeader({ file }: { file: DiffFile }) {
  const { label: path, change } = file
  return (
    <div className={styles.header}>
      <FileTypeIcon name={path.split('/').at(-1) ?? path} />
      <ReviewFileLink file={file} />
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
  )
}

export function WorkspaceDiff({
  files,
  completeContext,
  selected,
  jump,
  onTruncated,
}: {
  files: readonly ReviewFile[]
  completeContext: boolean
  selected: number
  jump: number
  onTruncated?: () => void
}) {
  const [result, setResult] = useState<{
    source: readonly ReviewFile[]
    completeContext: boolean
    files: DiffFile[]
  } | null>(null)
  const [selectedFile, setSelectedFile] = useState<{
    source: readonly ReviewFile[]
    completeContext: boolean
    index: number
    prepared: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>
  } | null>(null)
  useEffect(() => {
    let active = true
    void prepareDiffFiles(files, completeContext, () => active).then((parsed) => {
      if (active && parsed) setResult({ source: files, completeContext, files: parsed })
    })
    return () => {
      active = false
    }
  }, [files, completeContext])
  useEffect(() => {
    if (result?.source === files && result.files.some((file) => file.truncated)) onTruncated?.()
  }, [files, result, onTruncated])
  useEffect(() => {
    if (result?.source !== files || !result.files[selected]?.truncated) return
    let active = true
    void preparePagedDiffFile(files[selected]!, completeContext, () => active).then((prepared) => {
      if (active && prepared)
        setSelectedFile({ source: files, completeContext, index: selected, prepared })
    })
    return () => {
      active = false
    }
  }, [files, completeContext, result, selected])
  if (!result || result.source !== files || result.completeContext !== completeContext)
    return <p role="status">Loading diff…</p>
  if (result.files[selected]?.truncated) {
    if (
      !selectedFile ||
      selectedFile.source !== files ||
      selectedFile.completeContext !== completeContext ||
      selectedFile.index !== selected
    )
      return <p role="status">Loading diff…</p>
    return (
      <PagedWorkspaceRows
        key={`file:${selected}`}
        onTruncated={onTruncated}
        prepared={selectedFile.prepared}
        jump={jump}
      />
    )
  }
  return (
    <WorkspaceRows
      key="stack"
      onTruncated={onTruncated}
      initial={result.files}
      selected={selected}
      jump={jump}
    />
  )
}

function PagedWorkspaceRows({
  prepared,
  jump,
  onTruncated,
}: {
  prepared: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>
  jump: number
  onTruncated?: () => void
}) {
  const [page, setPage] = useState(0)
  const initial = useMemo(() => [diffFilePage(prepared, page)], [prepared, page])
  return (
    <div className={styles.list}>
      {prepared.pages > 1 && (
        <div className={styles.pages} aria-label="Diff pages">
          <PageButton type="button" disabled={page === 0} onClick={() => setPage(page - 1)}>
            Previous
          </PageButton>
          <span>
            Page {page + 1} of {prepared.pages}
          </span>
          <PageButton
            type="button"
            disabled={page + 1 === prepared.pages}
            onClick={() => setPage(page + 1)}
          >
            Next
          </PageButton>
        </div>
      )}
      <WorkspaceRows
        key={page}
        initial={initial}
        selected={0}
        jump={jump}
        onTruncated={onTruncated}
      />
    </div>
  )
}

function WorkspaceRows({
  initial,
  selected,
  jump,
  onTruncated,
}: {
  initial: DiffFile[]
  selected: number
  jump: number
  onTruncated?: () => void
}) {
  const [files, setFiles] = useState(initial)
  const stack = useMemo(() => diffStack(files), [files])
  useEffect(() => {
    if (files.some((file) => file.truncated)) onTruncated?.()
  }, [files, onTruncated])
  const frames = useMemo(() => new Map<number, number>(), [stack])
  const list = useRef<VirtualListHandle>(null)
  const position = useRef({ first: 0, y: 0 })
  const [sticky, setSticky] = useState<ReturnType<typeof stickyFile>>(null)
  const handled = useRef(jump)
  useEffect(() => {
    if (handled.current === jump) return
    handled.current = jump
    const index = stack.headers[selected]
    if (index !== undefined)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0 })
  }, [jump, selected, stack])
  function updateSticky() {
    const { first, y } = position.current
    const next = stickyFile(stack, frames, first, y)
    setSticky((previous) =>
      previous?.index === next?.index && previous?.offset === next?.offset ? previous : next,
    )
  }
  function expand(index: number, gap: ReviewGap, direction: ExpansionDirection) {
    setFiles((current) => expandDiffFile(current, index, gap.key, direction))
  }
  return (
    <div className={styles.list} aria-label="Workspace changes">
      <VirtualList
        ref={list}
        style={styles.virtualList}
        items={stack.items}
        initialIndex={stack.headers[selected]}
        itemKey={(item) => item.key}
        estimatedRowHeight={18}
        onRowFrame={(index, frame) => {
          frames.set(index, frame.y)
          updateSticky()
        }}
        onRange={({ first }) => {
          position.current.first = first
          updateSticky()
        }}
        onScroll={(event) => {
          position.current.y = event.offset.y
          updateSticky()
        }}
        renderItem={({ index, row, raw }) => {
          const file = files[index]!
          if (row === 'header') return <FileHeader file={file} />
          if (row === 'raw') return <pre className={styles.raw}>{raw}</pre>
          return <DiffRow row={row} expand={(gap, direction) => expand(index, gap, direction)} />
        }}
      />
      {sticky && (
        <div className={styles.sticky} style={{ top: sticky.offset }}>
          <FileHeader file={files[sticky.index]!} />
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
