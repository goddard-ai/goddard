import { DesktopLanguage, desktopText } from './desktop-language'
import { measuredViewportTop, type ListRowBounds } from './list-viewport'
import { DiffCodeRow } from './diff-code-row'
import { ReviewFileLink } from './git-review-links'
import { createButton } from 'onyxia/pandacss'
import { Tooltip, VirtualList } from 'one/ui'
import { useContext, useEffect, useState, useRef, useMemo } from 'react'
import type { VirtualListHandle } from 'one'
import {
  gapAction,
  type ExpansionDirection,
  type ReviewGap,
  type ReviewRow,
} from './git-review-context'
import {
  expandDiffFile,
  diffFilePage,
  diffStack,
  preparePagedDiffFile,
  prepareDiffFiles,
  REVIEW_LINE_LIMIT,
  stickyFile,
  type DiffFile,
} from './git-diff-stack'
import {
  restoreReviewContext,
  reviewAnchor,
  reviewLanding,
  anchorRowIndex,
  pageStartAnchor,
  type ReviewScrollAnchor,
} from './review-scroll'
import type { ReviewFile } from './workspace-review-data'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './git-file-diff.style'
import toolbar from './workspace-review-toolbar.style'

const PageButton = createButton(() => styles.pageButton)

export function DiffPages({
  page,
  pages,
  changePage,
}: {
  page: number
  pages: number
  changePage: (next: number) => void
}) {
  const locale = useContext(DesktopLanguage)
  if (pages <= 1) return null
  return (
    <div className={styles.pages} aria-label={desktopText(locale, 'diff.pages')}>
      <PageButton type="button" disabled={page === 0} onClick={() => changePage(page - 1)}>
        {desktopText(locale, 'diff.previous_page')}
      </PageButton>
      <span>{desktopText(locale, 'diff.page_count', { page: page + 1, total: pages })}</span>
      <PageButton type="button" disabled={page + 1 === pages} onClick={() => changePage(page + 1)}>
        {desktopText(locale, 'diff.next_page')}
      </PageButton>
    </div>
  )
}

function FileHeader({ file }: { file: DiffFile }) {
  const locale = useContext(DesktopLanguage)
  const { label: path, change } = file
  return (
    <div className={styles.header}>
      <FileTypeIcon name={path.split('/').at(-1) ?? path} />
      <ReviewFileLink file={file} />
      {change?.additions != null && (
        <span
          className={styles.additions}
          aria-label={desktopText(locale, 'diff.additions', { count: change.additions })}
        >
          +{change.additions}
        </span>
      )}
      {change?.deletions != null && (
        <span
          className={styles.deletions}
          aria-label={desktopText(locale, 'diff.deletions', { count: change.deletions })}
        >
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
  initialAnchor,
  onAnchorChange,
}: {
  files: readonly ReviewFile[]
  completeContext: boolean
  selected: number
  jump: number
  onTruncated?: () => void
  initialAnchor?: ReviewScrollAnchor | null
  onAnchorChange?: (anchor: ReviewScrollAnchor | null) => void
}) {
  const locale = useContext(DesktopLanguage)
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
    return <p role="status">{desktopText(locale, 'diff.preparing_review')}</p>
  if (result.files[selected]?.truncated) {
    if (
      !selectedFile ||
      selectedFile.source !== files ||
      selectedFile.completeContext !== completeContext ||
      selectedFile.index !== selected
    )
      return <p role="status">{desktopText(locale, 'diff.preparing_review')}</p>
    return (
      <PagedWorkspaceRows
        key={`file:${selected}`}
        onTruncated={onTruncated}
        prepared={selectedFile.prepared}
        jump={jump}
        fileIndex={selected}
        initialAnchor={initialAnchor}
        onAnchorChange={onAnchorChange}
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
      initialAnchor={initialAnchor}
      onAnchorChange={onAnchorChange}
    />
  )
}

function PagedWorkspaceRows({
  prepared,
  jump,
  onTruncated,
  fileIndex,
  initialAnchor,
  onAnchorChange,
}: {
  prepared: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>
  jump: number
  onTruncated?: () => void
  fileIndex: number
  initialAnchor?: ReviewScrollAnchor | null
  onAnchorChange?: (anchor: ReviewScrollAnchor | null) => void
}) {
  const [page, setPage] = useState(() => {
    if (
      !initialAnchor ||
      initialAnchor.index !== fileIndex ||
      initialAnchor.label !== prepared.file.label
    )
      return 0
    if (
      initialAnchor.raw &&
      prepared.file.rawLines?.[initialAnchor.raw.index] === initialAnchor.raw.text
    )
      return Math.floor(initialAnchor.raw.index / (REVIEW_LINE_LIMIT - 1))
    const row = anchorRowIndex(prepared.file, initialAnchor)
    return row === null ? 0 : Math.floor(row / (REVIEW_LINE_LIMIT - 1))
  })
  const initial = useMemo(() => [diffFilePage(prepared, page)], [prepared, page])
  function changePage(next: number) {
    const anchor = pageStartAnchor(prepared.file, fileIndex, next, REVIEW_LINE_LIMIT - 1)
    onAnchorChange?.(anchor)
    setPage(next)
  }
  return (
    <div className={styles.list}>
      <DiffPages page={page} pages={prepared.pages} changePage={changePage} />
      <WorkspaceRows
        key={page}
        initial={initial}
        selected={0}
        jump={jump}
        onTruncated={onTruncated}
        fileIndex={fileIndex}
        pageOffset={page * (REVIEW_LINE_LIMIT - 1)}
        initialAnchor={initialAnchor}
        onAnchorChange={onAnchorChange}
      />
    </div>
  )
}

function WorkspaceRows({
  initial,
  selected,
  jump,
  onTruncated,
  fileIndex,
  pageOffset = 0,
  initialAnchor,
  onAnchorChange,
}: {
  initial: DiffFile[]
  selected: number
  jump: number
  onTruncated?: () => void
  fileIndex?: number
  pageOffset?: number
  initialAnchor?: ReviewScrollAnchor | null
  onAnchorChange?: (anchor: ReviewScrollAnchor | null) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [files, setFiles] = useState(() => restoreReviewContext(initial, initialAnchor, fileIndex))
  const stack = useMemo(() => diffStack(files), [files])
  useEffect(() => {
    if (files.some((file) => file.truncated)) onTruncated?.()
  }, [files, onTruncated])
  const frames = useMemo(() => new Map<string, ListRowBounds>(), [stack])
  const list = useRef<VirtualListHandle>(null)
  const range = useRef({ first: 0, end: 0 })
  const position = useRef({ top: 0, y: 0, scrolled: false })
  const [sticky, setSticky] = useState<ReturnType<typeof stickyFile>>(null)
  const handled = useRef(jump)
  const [landing] = useState(() =>
    reviewLanding(files, stack.headers, selected, initialAnchor, fileIndex, pageOffset),
  )
  const restore = useRef(landing.viewOffset !== 0)
  useEffect(() => {
    if (handled.current === jump) return
    handled.current = jump
    restore.current = false
    const index = stack.headers[selected]
    if (index !== undefined)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0 })
  }, [jump, selected, stack])
  function updateViewport() {
    const state = position.current
    const top = measuredViewportTop(stack.items, frames, range.current, state.y, state.top)
    if (top === undefined) return
    state.top = top
    const next = stickyFile(stack, frames, top, state.y)
    setSticky((previous) =>
      previous?.index === next?.index && previous?.offset === next?.offset ? previous : next,
    )
    if (!state.scrolled || !onAnchorChange) return
    state.scrolled = false
    const item = stack.items[top]!
    const offset = frames.get(item.key)!.y - state.y
    onAnchorChange(reviewAnchor(files[item.index]!, item, offset, fileIndex, pageOffset))
  }
  function expand(index: number, gap: ReviewGap, direction: ExpansionDirection) {
    setFiles((current) => expandDiffFile(current, index, gap.key, direction))
  }
  return (
    <div className={styles.list} aria-label={desktopText(locale, 'diff.workspace_changes')}>
      <VirtualList
        ref={list}
        style={styles.virtualList}
        items={stack.items}
        initialIndex={landing.index}
        itemKey={(item) => item.key}
        estimatedRowHeight={18}
        onRowFrame={(index, frame) => {
          const item = stack.items[index]
          if (!item) return
          frames.set(item.key, { y: frame.y, height: frame.height })
          if (restore.current && index === landing.index && list.current) {
            restore.current = false
            list.current.scrollToIndex({ index, animated: false, viewOffset: landing.viewOffset })
          }
          updateViewport()
        }}
        onRange={({ first, end }) => {
          range.current = { first, end }
          updateViewport()
        }}
        onScroll={(event) => {
          if (event.phase !== 'scroll') return
          if (event.userInitiated) restore.current = false
          position.current.y = event.offset.y
          position.current.scrolled = !restore.current
          updateViewport()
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
  const locale = useContext(DesktopLanguage)
  function gapEvents(gap: ReviewGap, direction: Exclude<ExpansionDirection, 'all'>) {
    return {
      onClick: (event: React.MouseEvent) => expand(gap, gapAction(direction, event.shiftKey)),
      onKeyDown: (event: React.KeyboardEvent) => {
        if (event.nativeEvent.isComposing || (event.key !== 'Enter' && event.key !== ' ')) return
        event.preventDefault()
        event.stopPropagation()
        if (!event.repeat) expand(gap, gapAction(direction, event.shiftKey))
      },
    }
  }
  function gapControl(gap: ReviewGap, direction: Exclude<ExpansionDirection, 'all'>) {
    const title =
      direction === 'start'
        ? desktopText(locale, 'diff.expand_context_below')
        : direction === 'end'
          ? desktopText(locale, 'diff.expand_context_above')
          : desktopText(locale, 'diff.expand_context')
    return (
      <Tooltip.Root key={direction}>
        <Tooltip.Trigger
          className={styles.gapButton}
          aria-label={title}
          {...gapEvents(gap, direction)}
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
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">
          {title}
        </Tooltip.Popup>
      </Tooltip.Root>
    )
  }
  if (row.kind === 'gap') {
    const count = row.missing ?? row.end - row.start
    const directions: Exclude<ExpansionDirection, 'all'>[] =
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
          {!row.missing && directions.map((direction) => gapControl(row, direction))}
        </div>
        {row.missing ? (
          <span className={styles.gapUnavailable}>
            {desktopText(locale, 'diff.unmodified_lines', { count })}
          </span>
        ) : (
          <Tooltip.Root>
            <Tooltip.Trigger className={styles.gapLabel} {...gapEvents(row, 'both')}>
              {desktopText(locale, 'diff.unmodified_lines', { count })}
            </Tooltip.Trigger>
            <Tooltip.Popup className={toolbar.tip} side="bottom">
              {desktopText(locale, 'diff.expand_context')}
            </Tooltip.Popup>
          </Tooltip.Root>
        )}
      </div>
    )
  }
  return <DiffCodeRow line={row.line} openLine={openLine} />
}
