import { DesktopLanguage, desktopText } from './desktop-language'
import reviewStyles from './workspace-review.style'
import { focusReviewTree } from './task-panel'
import { TreeResize } from './tree-resize'
import type { WorkspaceTreeState } from './workspace-tree-state'
import { reviewTreeBounds } from './workspace-tree-width'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { Input, VirtualList } from 'one/ui'
import {
  type ReactNode,
  type RefObject,
  useContext,
  useSyncExternalStore,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react'
import { ReviewPath } from './git-review-links'
import { FileTypeIcon } from './file-type-icon-view'
import { WorkspaceDiff } from './git-file-diff'
import {
  reconcileReviewDirectories,
  reviewDirectories,
  reviewCursorIndex,
  reviewTreeRows,
  initialReviewFilter,
  initialReviewSelection,
  reviewSelectionIndex,
  reviewTreeKey,
  reviewRowAlignment,
  reviewTreeScroll,
  restoreReviewCursor,
  type ReviewTreeRow,
} from './review-tree'
import type { ReviewFile, WorkspaceReviewSource } from './workspace-review-data'
import type { ReviewSelection, ReviewTreeMemory, ReviewTreeVisit } from './review-navigation'
import { anchorFileIndex, type ReviewScrollAnchor } from './review-scroll'
import styles from './review-files.style'

const ReviewTreeButton = createButton(() => styles.row)

export function ReviewFiles({
  treeState,
  treeVisit,
  source,
  files,
  initialPath,
  initialSelection,
  initialTree,
  initialTreeOffset,
  onTreeScroll,
  initialFilter,
  initialAnchor,
  onSelectionChange,
  onTreeChange,
  onFilterChange,
  onAnchorChange,
  completeContext,
  onSelectFile,
  onTruncated,
}: {
  treeState?: WorkspaceTreeState
  treeVisit?: ReviewTreeVisit
  source?: WorkspaceReviewSource
  files: readonly ReviewFile[]
  initialPath?: string | null
  initialSelection?: ReviewSelection | null
  initialTree?: ReviewTreeMemory | null
  initialTreeOffset?: number
  onTreeScroll?: (offset: number) => void
  initialFilter?: string
  initialAnchor?: ReviewScrollAnchor | null
  onSelectionChange?: (selection: ReviewSelection) => void
  onTreeChange?: (tree: ReviewTreeMemory) => void
  onFilterChange?: (filter: string) => void
  onAnchorChange?: (anchor: ReviewScrollAnchor | null) => void
  completeContext: boolean
  onTruncated?: () => void
  onSelectFile?: (index: number) => void
}) {
  const panel = useRef<HTMLDivElement>(null)
  const directories = useMemo(() => reviewDirectories(files), [files])
  const previousDirectories = useRef(directories)
  const [expanded, setExpanded] = useState(() => {
    const open = initialTree
      ? reconcileReviewDirectories(initialTree.directories, initialTree.expanded, directories)
      : new Set(directories)
    const target = initialPath && files.find((file) => file.label === initialPath)
    if (target) {
      for (const directory of reviewDirectories([target])) open.add(directory)
    }
    return open
  })
  const expandedRef = useRef(expanded)
  const locale = useContext(DesktopLanguage)
  const commit = !!onSelectFile
  const [anchor] = useState(() => {
    if (initialPath || commit || !initialAnchor) return null
    const index = anchorFileIndex(files, initialAnchor)
    return index < 0 ? null : { ...initialAnchor, index }
  })
  const anchorRef = useRef(anchor)
  const [selected, setSelected] = useState(() =>
    initialReviewSelection(files, initialPath, anchor ?? initialSelection),
  )
  const [jump, setJump] = useState(0)
  const [filter, setFilter] = useState(() => initialReviewFilter(files, initialPath, initialFilter))
  const rows = useMemo(() => reviewTreeRows(files, expanded, filter), [files, expanded, filter])
  const [restored] = useState(() =>
    restoreReviewCursor(rows, source && treeVisit?.read(source), filter, initialPath),
  )
  const startOffset = restored?.offset ?? initialTreeOffset
  const list = useRef<VirtualListHandle>(null)
  const viewport = useRef({ y: 0, height: 0, content: 0 })
  const [restoreScroll] = useState(() => reviewTreeScroll(startOffset ?? 0))
  function restoreTree() {
    if (!list.current) return
    const y = restoreScroll(viewport.current.height, viewport.current.content)
    if (y === null) return
    viewport.current.y = y
    onTreeScroll?.(y)
    list.current.scrollTo({ y, animated: false })
  }
  const rowHeight = commit ? 26 : 30
  const movingFocus = useRef(false)
  const tree = useRef<HTMLDivElement>(null)
  const hasWorkspaceFiles = !commit && files.length > 0
  useEffect(() => {
    if (!hasWorkspaceFiles) return
    // The initial focus handoff may arrive after the list restores its offset.
    // A later keyboard entry should still reveal the cursor.
    movingFocus.current = !!restored
    focusReviewTree(tree.current)
    movingFocus.current = false
  }, [hasWorkspaceFiles, restored])
  const [cursor, setCursor] = useState<string | null>(restored?.cursor ?? null)
  const [focused, setFocused] = useState(false)
  useEffect(() => {
    const previous = previousDirectories.current
    const next = reconcileReviewDirectories(previous, expandedRef.current, directories)
    expandedRef.current = next
    setExpanded(next)
    previousDirectories.current = directories
    onTreeChange?.({ directories, expanded: next })
  }, [directories, onTreeChange])
  const selectedIndex = reviewSelectionIndex(files, selected)
  useEffect(() => {
    const label = files[selectedIndex]?.label ?? null
    if (selected.index !== selectedIndex || selected.label !== label)
      setSelected({ label, index: selectedIndex })
  }, [files, selected, selectedIndex])
  useEffect(() => {
    const file = files[selectedIndex]
    if (file) onSelectionChange?.({ label: file.label, index: selectedIndex })
  }, [files, selectedIndex, onSelectionChange])
  function toggle(path: string) {
    const next = new Set(expandedRef.current)
    if (!next.delete(path)) next.add(path)
    expandedRef.current = next
    setExpanded(next)
    onTreeChange?.({ directories, expanded: next })
  }
  const cursorIndex = useMemo(
    () => reviewCursorIndex(rows, cursor, selectedIndex),
    [rows, cursor, selectedIndex],
  )
  const current = rows[cursorIndex]
  const [initialTreeIndex] = useState(() =>
    startOffset === undefined && current?.kind === 'file' && current.index === selectedIndex
      ? cursorIndex
      : undefined,
  )
  useEffect(() => {
    setCursor(current?.key ?? null)
  }, [current?.key])
  useLayoutEffect(() => {
    if (!treeVisit || !source) return
    const key = current?.key
    return () => {
      treeVisit.remember(source, key ? { cursor: key, filter, offset: viewport.current.y } : null)
    }
  }, [treeVisit, source, current?.key, filter])
  function focusRow(index: number) {
    const row = rows[index]
    if (!row) return
    setCursor(row.key)
    const viewPosition = reviewRowAlignment(index, rowHeight, viewport.current)
    if (viewPosition !== null) list.current?.scrollToIndex({ index, animated: false, viewPosition })
  }
  function activate(row: ReviewTreeRow) {
    if (row.kind === 'directory') toggle(row.path)
    else {
      const selection = { label: files[row.index]!.label, index: row.index }
      anchorRef.current = null
      onAnchorChange?.(null)
      setSelected(selection)
      onSelectionChange?.(selection)
      setJump((value) => value + 1)
      onSelectFile?.(row.index)
    }
  }
  function handleKey(
    event: { key: string; preventDefault(): void; stopPropagation(): void },
    row: ReviewTreeRow,
    index: number,
  ) {
    const target = reviewTreeKey(rows, index, event.key)
    if (target === null) return
    if (target === 'activate') activate(row)
    event.preventDefault()
    event.stopPropagation()
    if (typeof target === 'number') focusRow(target)
  }
  if (commit && !files.length) return <p>{desktopText(locale, 'diff.no_changes')}</p>
  return (
    <div className={styles.content} ref={panel}>
      {!commit && !files.length && (
        <div className={reviewStyles.empty} role="status">
          <strong>{desktopText(locale, 'diff.no_changes')}</strong>
          <span>{desktopText(locale, 'diff.no_changes_description')}</span>
        </div>
      )}
      {hasWorkspaceFiles && (
        <div className={styles.diff}>
          <WorkspaceDiff
            onTruncated={onTruncated}
            files={files}
            selected={Math.max(0, selectedIndex)}
            jump={jump}
            initialAnchor={anchorRef.current}
            onAnchorChange={(next) => {
              anchorRef.current = next
              onAnchorChange?.(next)
            }}
            completeContext={completeContext}
          />
        </div>
      )}
      <TreePane state={treeState} panel={panel}>
        {initialPath && !files.some((item) => item.label === initialPath) && (
          <p role="status">{desktopText(locale, 'diff.selected_missing')}</p>
        )}
        {!commit && (
          <div className={styles.filterBar}>
            <div className={styles.field}>
              <svg
                width="13"
                height="13"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <circle cx="11" cy="11" r="8" />
                <path d="m21 21-4.35-4.35" />
              </svg>
              <Input
                className={styles.filter}
                aria-label={desktopText(locale, 'diff.filter_files')}
                placeholder={desktopText(locale, 'diff.filter_files')}
                value={filter}
                onValueChange={(value) => {
                  setFilter(value)
                  onFilterChange?.(value)
                }}
              />
            </div>
          </div>
        )}
        <div
          className={onSelectFile ? styles.files : styles.workspaceFiles}
          role="tree"
          aria-label={
            commit
              ? desktopText(locale, 'git_panel.files')
              : desktopText(locale, 'diff.changed_files')
          }
          ref={tree}
          tabIndex={0}
          aria-activedescendant={
            current ? `review-tree-${encodeURIComponent(current.key)}` : undefined
          }
          onFocus={(event) => {
            if (event.target !== event.currentTarget) return
            setFocused(true)
            if (!movingFocus.current) focusRow(cursorIndex)
          }}
          onBlur={() => setFocused(false)}
          onKeyDown={(event) => {
            if (current) handleKey(event, current, cursorIndex)
          }}
        >
          <VirtualList
            ref={list}
            items={rows}
            itemKey={(row) => row.key}
            initialIndex={initialTreeIndex}
            estimatedRowHeight={rowHeight}
            onViewportLayout={(size) => {
              viewport.current.height = size.height
              restoreTree()
            }}
            onContentLayout={
              onTreeScroll || treeVisit
                ? (size) => {
                    viewport.current.content = size.height
                    restoreTree()
                  }
                : undefined
            }
            onScroll={(event) => {
              viewport.current.y = event.offset.y
              onTreeScroll?.(event.offset.y)
            }}
            style={styles.virtualList}
            renderItem={(row, index) => (
              <div className={commit ? styles.commitSlot : styles.slot}>
                <ReviewTreeButton
                  data-commit={commit ? 'true' : undefined}
                  id={`review-tree-${encodeURIComponent(row.key)}`}
                  tabIndex={-1}
                  data-cursor={focused && index === cursorIndex ? 'true' : undefined}
                  type="button"
                  role="treeitem"
                  aria-level={row.depth + 1}
                  aria-expanded={row.kind === 'directory' ? row.expanded : undefined}
                  aria-selected={row.kind === 'file' ? selectedIndex === row.index : undefined}
                  aria-label={
                    row.kind === 'file'
                      ? [files[row.index]!.label, files[row.index]!.change?.status]
                          .filter(Boolean)
                          .join(', ')
                      : undefined
                  }
                  style={{
                    paddingLeft: `${(commit ? 10 : 7) + (row.kind === 'file' ? 16 : 0) + row.depth * 14}px`,
                  }}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    movingFocus.current = true
                    tree.current?.focus()
                    movingFocus.current = false
                    setCursor(row.key)
                    activate(row)
                  }}
                >
                  {row.kind === 'directory' ? (
                    <>
                      <svg
                        width="10"
                        height="10"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        aria-hidden="true"
                      >
                        <path d={row.expanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
                      </svg>
                      <svg
                        className={styles.folder}
                        width={commit ? 12 : 13}
                        height={commit ? 12 : 13}
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        aria-hidden="true"
                      >
                        <path d="M20 20H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2Z" />
                      </svg>
                    </>
                  ) : (
                    <FileTypeIcon name={row.name} size={commit ? 12 : 13} />
                  )}
                  {row.kind === 'file' ? (
                    <ReviewPath
                      className={styles.name}
                      path={files[row.index]!.label}
                      name={row.name}
                    />
                  ) : (
                    <span className={styles.name}>{row.name}</span>
                  )}
                  {row.kind === 'file' && files[row.index]?.change && (
                    <span
                      aria-hidden="true"
                      className={`${commit ? styles.commitStatus : styles.status} ${styles[!commit && files[row.index]!.change!.status === 'binary' ? 'modified' : files[row.index]!.change!.status]}`}
                    >
                      {
                        { added: 'A', deleted: 'D', modified: 'M', binary: 'B' }[
                          files[row.index]!.change!.status
                        ]
                      }
                    </span>
                  )}
                </ReviewTreeButton>
              </div>
            )}
          />
        </div>
        {filter && !rows.length && <p>{desktopText(locale, 'file_finder.no_results')}</p>}
      </TreePane>
    </div>
  )
}

function TreePane({
  state,
  panel,
  children,
}: {
  state?: WorkspaceTreeState
  panel: RefObject<HTMLDivElement | null>
  children: ReactNode
}) {
  if (!state) return <div className={styles.commitTree}>{children}</div>
  return (
    <ReviewTreePane state={state} panel={panel}>
      {children}
    </ReviewTreePane>
  )
}

function ReviewTreePane({
  state,
  panel,
  children,
}: {
  state: WorkspaceTreeState
  panel: RefObject<HTMLDivElement | null>
  children: ReactNode
}) {
  const locale = useContext(DesktopLanguage)
  const [panelWidth, setPanelWidth] = useState(0)
  const { width } = useSyncExternalStore(state.subscribe, state.getSnapshot, state.getSnapshot)
  useEffect(() => {
    const element = panel.current
    if (!element) return
    const measure = () => setPanelWidth(element.getBoundingClientRect().width)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [panel])
  const bounds = reviewTreeBounds(panelWidth, width)
  return (
    <div className={styles.tree} style={{ width: bounds.width }}>
      <TreeResize
        label={desktopText(locale, 'diff.resize_tree')}
        minimum={bounds.minimum}
        maximum={bounds.maximum}
        displayedWidth={bounds.width}
        setWidth={state.setWidth}
      />
      {children}
    </div>
  )
}
