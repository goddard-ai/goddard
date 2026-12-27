import { DesktopLanguage, desktopText } from './desktop-language'
import { commitEditorPath, editorLine } from './git-editor'
import { detectFileApp, openEditorFile } from './workspace-open-in.macos'
import { useContext, useLayoutEffect, useState, useEffect, useMemo, useRef } from 'react'
import { Tooltip, VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { FileTypeIcon } from './file-type-icon-view'
import { DiffRow } from './git-file-diff'
import {
  diffFilePage,
  diffStack,
  expandDiffFile,
  preparePagedDiffFile,
  type DiffFile,
} from './git-diff-stack'
import type { ExpansionDirection } from './git-review-context'
import type { CommitView, commitView } from './git-commit-overview-state'
import diff from './git-file-diff.style'
import styles from './git-commit-files.style'

const Header = createButton(() => styles.header)
const PageButton = createButton(() => diff.pageButton)
export function CommitFiles({
  view,
  files,
  dispatch,
}: {
  view: CommitView
  files: DiffFile[]
  dispatch: (action: Parameters<typeof commitView>[1]) => void
}) {
  const selectedFile = files[view.selected]
  const [prepared, setPrepared] = useState<{
    request: CommitView['request']
    file: DiffFile
    completeContext: boolean
    result: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>
  } | null>(null)
  useEffect(() => {
    if (!selectedFile?.truncated) return
    let active = true
    void preparePagedDiffFile(selectedFile, view.completeContext, () => active).then((result) => {
      if (active && result)
        setPrepared({
          request: view.request,
          file: selectedFile,
          completeContext: view.completeContext,
          result,
        })
    })
    return () => {
      active = false
    }
  }, [selectedFile, view.completeContext, view.request])
  if (selectedFile?.truncated) {
    if (
      !prepared ||
      prepared.file !== selectedFile ||
      prepared.request !== view.request ||
      prepared.completeContext !== view.completeContext
    )
      return <p role="status">Loading diff…</p>
    return (
      <PagedCommitFiles
        key={view.selected}
        prepared={prepared.result}
        view={view}
        dispatch={dispatch}
      />
    )
  }
  return <CommitStack view={view} files={files} dispatch={dispatch} />
}

function PagedCommitFiles({
  prepared,
  view,
  dispatch,
}: {
  prepared: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>
  view: CommitView
  dispatch: (action: Parameters<typeof commitView>[1]) => void
}) {
  const [page, setPage] = useState(0)
  const [expanded, setExpanded] = useState<{ page: number; file: DiffFile } | null>(null)
  const file = expanded?.page === page ? expanded.file : diffFilePage(prepared, page)
  const originalIndex = view.selected
  const pagedView = {
    ...view,
    selected: 0,
    collapsed: view.collapsed.has(originalIndex) ? new Set([0]) : new Set<number>(),
  }
  return (
    <div className={diff.list}>
      {prepared.pages > 1 && (
        <div className={diff.pages} aria-label="Diff pages">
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
      <CommitStack
        key={page}
        view={pagedView}
        files={[file]}
        dispatch={dispatch}
        onToggle={() => dispatch({ type: 'toggle', request: view.request, index: originalIndex })}
        onExpand={(key, direction) =>
          setExpanded((previous) => ({
            page,
            file: expandDiffFile(
              [previous?.page === page ? previous.file : diffFilePage(prepared, page)],
              0,
              key,
              direction,
            )[0]!,
          }))
        }
      />
    </div>
  )
}

function CommitStack({
  view,
  files,
  dispatch,
  onToggle,
  onExpand,
}: {
  view: CommitView
  files: DiffFile[]
  dispatch: (action: Parameters<typeof commitView>[1]) => void
  onToggle?: () => void
  onExpand?: (key: string, direction: ExpansionDirection) => void
}) {
  const list = useRef<VirtualListHandle>(null)
  const { collapsed, request, jump, selected } = view
  const { items, headers } = useMemo(() => diffStack(files, collapsed), [files, collapsed])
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
  const locale = useContext(DesktopLanguage)
  const label = app ? desktopText(locale, 'git_panel.open_file_in', { app: app.label }) : desktopText(locale, 'git_panel.open_file')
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
  const [initialIndex] = useState(() => headers[selected])
  const handled = useRef(jump)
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
        initialIndex={initialIndex}
        itemKey={(item) => item.key}
        estimatedRowHeight={18}
        renderItem={({ row, index, raw }) => {
          const file = files[index]!
          const path = request.local ? file.path : null
          const line =
            row !== 'header' && row !== 'raw' && row.kind === 'line' ? editorLine(row.line) : null
          if (row === 'raw') return <pre className={diff.raw}>{raw}</pre>
          if (row !== 'header')
            return (
              <DiffRow
                row={row}
                openLine={path && line ? () => void open(path, line) : undefined}
                expand={(gap, direction) =>
                  onExpand
                    ? onExpand(gap.key, direction)
                    : dispatch({ type: 'expand', request, index, key: gap.key, direction })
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
                onClick={() =>
                  onToggle ? onToggle() : dispatch({ type: 'toggle', request, index })
                }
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
