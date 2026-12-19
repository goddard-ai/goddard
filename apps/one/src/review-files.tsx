import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { Input, VirtualList } from 'one/ui'
import { useEffect, useMemo, useRef, useState } from 'react'
import { FileTypeIcon } from './file-type-icon-view'
import { WorkspaceDiff } from './git-file-diff'
import {
  reconcileReviewDirectories,
  reviewDirectories,
  reviewCursorIndex,
  reviewTreeRows,
  selectReviewFile,
  type ReviewTreeRow,
} from './review-tree'
import type { ReviewFile } from './workspace-review-data'
import styles from './review-files.style'

const ReviewTreeButton = createButton(() => styles.row)

export function ReviewFiles({
  files,
  initialPath,
  completeContext,
  onSelectFile,
}: {
  files: readonly ReviewFile[]
  initialPath?: string | null
  completeContext: boolean
  onSelectFile?: (index: number) => void
}) {
  const directories = useMemo(() => reviewDirectories(files), [files])
  const previousDirectories = useRef(directories)
  const [expanded, setExpanded] = useState(() => new Set(directories))
  const [selected, setSelected] = useState<string | null>(() =>
    selectReviewFile(files, initialPath),
  )
  const [jump, setJump] = useState(0)
  const [filter, setFilter] = useState('')
  const list = useRef<VirtualListHandle>(null)
  const clicking = useRef(false)
  const tree = useRef<HTMLDivElement>(null)
  const [cursor, setCursor] = useState<string | null>(null)
  const [focused, setFocused] = useState(false)
  useEffect(() => {
    const previous = previousDirectories.current
    setExpanded((current) => reconcileReviewDirectories(previous, current, directories))
    previousDirectories.current = directories
  }, [directories])
  useEffect(() => {
    setSelected((current) => selectReviewFile(files, current))
  }, [files])
  const selectedIndex = files.findIndex((file) => file.label === selected)
  const file = files[selectedIndex < 0 ? 0 : selectedIndex]
  const rows = useMemo(() => reviewTreeRows(files, expanded, filter), [files, expanded, filter])
  function toggle(path: string) {
    setExpanded((current) => {
      const next = new Set(current)
      if (!next.delete(path)) next.add(path)
      return next
    })
  }
  const cursorIndex = useMemo(
    () => reviewCursorIndex(rows, cursor, selectedIndex),
    [rows, cursor, selectedIndex],
  )
  const current = rows[cursorIndex]
  useEffect(() => {
    setCursor(current?.key ?? null)
  }, [current?.key])
  function focusRow(index: number) {
    const row = rows[index]
    if (!row) return
    setCursor(row.key)
    list.current?.scrollToIndex({ index, animated: false })
  }
  function activate(row: ReviewTreeRow) {
    if (row.kind === 'directory') toggle(row.path)
    else {
      setSelected(files[row.index]!.label)
      setJump((value) => value + 1)
      onSelectFile?.(row.index)
    }
  }
  function handleKey(
    event: { key: string; preventDefault(): void; stopPropagation(): void },
    row: ReviewTreeRow,
    index: number,
  ) {
    let target: number | undefined
    if (event.key === 'Enter' || event.key === ' ') activate(row)
    else if (event.key === 'ArrowUp') target = Math.max(0, index - 1)
    else if (event.key === 'ArrowDown') target = Math.min(rows.length - 1, index + 1)
    else if (event.key === 'Home') target = 0
    else if (event.key === 'End') target = rows.length - 1
    else if (event.key === 'ArrowLeft') {
      if (row.kind === 'directory' && row.expanded && !filter.trim()) toggle(row.path)
      else
        for (let i = index - 1; i >= 0; i--)
          if (rows[i]!.kind === 'directory' && rows[i]!.depth < row.depth) {
            target = i
            break
          }
    } else if (event.key === 'ArrowRight') {
      if (row.kind === 'directory' && !row.expanded) toggle(row.path)
      else if (row.kind === 'directory' && rows[index + 1]?.depth > row.depth) target = index + 1
    } else return
    event.preventDefault()
    event.stopPropagation()
    if (target !== undefined) focusRow(target)
  }
  if (!files.length) return <p>No changes.</p>
  return (
    <div className={styles.content}>
      {!onSelectFile && (
        <div className={styles.diff}>
          <WorkspaceDiff
            files={files}
            selected={Math.max(0, selectedIndex)}
            jump={jump}
            completeContext={completeContext}
          />
        </div>
      )}
      <div className={onSelectFile ? styles.commitTree : styles.tree}>
        {initialPath && !files.some((item) => item.label === initialPath) && (
          <p role="status">The selected file is no longer in this review.</p>
        )}
        <Input
          className={styles.filter}
          aria-label="Filter files"
          placeholder="Filter files…"
          value={filter}
          onValueChange={setFilter}
        />
        <div
          className={onSelectFile ? styles.files : styles.workspaceFiles}
          role="tree"
          aria-label="Changed files"
          ref={tree}
          tabIndex={0}
          aria-activedescendant={
            current ? `review-tree-${encodeURIComponent(current.key)}` : undefined
          }
          onFocus={(event) => {
            if (event.target !== event.currentTarget) return
            setFocused(true)
            if (!clicking.current) focusRow(cursorIndex)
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
            estimatedRowHeight={30}
            style={styles.virtualList}
            renderItem={(row, index) => (
              <ReviewTreeButton
                id={`review-tree-${encodeURIComponent(row.key)}`}
                tabIndex={-1}
                data-cursor={focused && index === cursorIndex ? 'true' : undefined}
                type="button"
                role="treeitem"
                aria-level={row.depth + 1}
                aria-expanded={row.kind === 'directory' ? row.expanded : undefined}
                aria-selected={
                  row.kind === 'file' ? file?.label === files[row.index]?.label : undefined
                }
                aria-label={
                  row.kind === 'file' && files[row.index]?.change
                    ? `${row.name}, ${files[row.index]!.change!.status}`
                    : undefined
                }
                style={{ paddingLeft: `${8 + row.depth * 14}px` }}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => {
                  clicking.current = true
                  tree.current?.focus()
                  clicking.current = false
                  setCursor(row.key)
                  activate(row)
                }}
              >
                {row.kind === 'directory' ? (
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
                ) : (
                  <FileTypeIcon name={row.name} />
                )}
                <span className={styles.name}>{row.name}</span>
                {row.kind === 'file' && files[row.index]?.change && (
                  <span
                    aria-hidden="true"
                    className={`${styles.status} ${styles[files[row.index]!.change!.status]}`}
                  >
                    {
                      { added: 'A', deleted: 'D', modified: 'M', binary: 'B' }[
                        files[row.index]!.change!.status
                      ]
                    }
                  </span>
                )}
              </ReviewTreeButton>
            )}
          />
        </div>
        {filter && !rows.length && <p>No matching files.</p>}
      </div>
    </div>
  )
}
