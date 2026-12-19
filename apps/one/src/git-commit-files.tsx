import { useEffect, useMemo, useRef } from 'react'
import { VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { FileTypeIcon } from './file-type-icon-view'
import { DiffRow } from './git-file-diff'
import { commitStack, type CommitFile } from './git-commit-stack'
import type { CommitView, commitView } from './git-commit-overview-state'
import diff from './git-file-diff.style'
import styles from './git-commit-files.style'

const Header = createButton(() => styles.header)
export function CommitFiles({
  view,
  files,
  dispatch,
}: {
  view: CommitView
  files: CommitFile[]
  dispatch: (action: Parameters<typeof commitView>[1]) => void
}) {
  const list = useRef<VirtualListHandle>(null)
  const { collapsed, request, jump, selected } = view
  const { items, headers } = useMemo(() => commitStack(files, collapsed), [files, collapsed])
  const handled = useRef(0)
  useEffect(() => {
    if (handled.current === jump) return
    handled.current = jump
    const index = headers[selected]
    if (index !== undefined)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0 })
  }, [jump, headers, selected])
  return (
    <div className={diff.list} aria-label="Commit changes">
      <VirtualList
        ref={list}
        style={diff.virtualList}
        items={items}
        itemKey={(item) => item.key}
        estimatedRowHeight={18}
        renderItem={({ row, index }) => {
          const file = files[index]!
          if (row === 'raw')
            return <pre className={diff.raw}>{file.patch || 'No text diff available.'}</pre>
          if (row !== 'header')
            return (
              <DiffRow
                row={row}
                expand={(gap, direction) =>
                  dispatch({ type: 'expand', request, index, key: gap.key, direction })
                }
              />
            )
          const closed = collapsed.has(index)
          return (
            <Header
              type="button"
              aria-expanded={!closed}
              aria-label={file.label}
              onClick={() => dispatch({ type: 'toggle', request, index })}
            >
              <FileTypeIcon name={file.label.split('/').at(-1) ?? file.label} />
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
                <path d={closed ? 'm9 6 6 6-6 6' : 'm6 9 6 6 6-6'} />
              </svg>
              <span className={diff.path}>{file.label}</span>
              {file.change?.additions != null && (
                <span className={diff.additions}>+{file.change.additions}</span>
              )}
              {file.change?.deletions != null && (
                <span className={diff.deletions}>−{file.change.deletions}</span>
              )}
            </Header>
          )
        }}
      />
    </div>
  )
}
