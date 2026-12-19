import { commitEditorPath, editorLine } from './git-editor'
import { detectFileApp, openEditorFile } from './workspace-open-in.macos'
import { useLayoutEffect, useState, useEffect, useMemo, useRef } from 'react'
import { Tooltip, VirtualList } from 'one/ui'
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
  const [app, setApp] = useState<ReturnType<typeof detectFileApp>>()
  const [error, setError] = useState<string | null>(null)
  const ticket = useRef(0)
  useLayoutEffect(
    () => () => {
      ticket.current++
    },
    [request],
  )
  useEffect(() => {
    if (request.local) setApp(detectFileApp())
  }, [request])
  const label = app ? 'Open in ' + app.label : 'Open file in editor'
  async function open(path: string, line?: number) {
    const id = ++ticket.current
    const current = () => ticket.current === id
    setError(null)
    try {
      const target = await commitEditorPath(request, path, current)
      if (target && current()) await openEditorFile(target, app, line)
    } catch {
      if (current()) setError('Could not open ' + path + ' in the editor.')
    }
  }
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
      {error && <p role="alert">{error}</p>}
      <VirtualList
        ref={list}
        style={diff.virtualList}
        items={items}
        itemKey={(item) => item.key}
        estimatedRowHeight={18}
        renderItem={({ row, index }) => {
          const file = files[index]!
          const path = request.local ? file.path : null
          const line =
            row !== 'header' && row !== 'raw' && row.kind === 'line' ? editorLine(row.line) : null
          if (row === 'raw')
            return <pre className={diff.raw}>{file.patch || 'No text diff available.'}</pre>
          if (row !== 'header')
            return (
              <DiffRow
                row={row}
                openLine={path && line ? () => void open(path, line) : undefined}
                expand={(gap, direction) =>
                  dispatch({ type: 'expand', request, index, key: gap.key, direction })
                }
              />
            )
          const closed = collapsed.has(index)
          return (
            <div className={styles.bar}>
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
              {path && (
                <Tooltip.Root>
                  <Tooltip.Trigger
                    className={styles.open}
                    aria-label={label}
                    onClick={() => void open(path)}
                  >
                    <svg
                      width="13"
                      height="13"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                    </svg>
                  </Tooltip.Trigger>
                  <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
                    {label}
                  </Tooltip.Popup>
                </Tooltip.Root>
              )}
            </div>
          )
        }}
      />
    </div>
  )
}
