import { DesktopLanguage, desktopText } from './desktop-language'
import { KeyboardMenuPopup } from './git-row-menu'
import { opensRowMenu } from './git-row-menu-keys'
import { treeMenuTarget } from './workspace-menu-actions'
import { TreeResize } from './tree-resize'
import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import type { VirtualListHandle } from 'one'
import { VirtualList } from 'one/ui'
import { useContext, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { fileFinderTarget, isWindowsWorkspacePath } from './file-finder-search'
import type { GitFileTarget } from './git-file-content'
import { readWorkspaceTree } from './workspace-tree-data'
import type { WorkspaceTreeState } from './workspace-tree-state'
import { fittedTreeWidth, TREE_MIN_WIDTH, treeWidthLimit } from './workspace-tree-width'
import { useWorkspaceMenu } from './workspace-menu'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './workspace-tree.style'
import { useWorkspaceTreePersistence } from './workspace-tree-persistence'
import { workspaceTreeViewport, TREE_ROW_HEIGHT } from './workspace-tree-viewport'
import { reviewRowAlignment } from './review-tree'

const TreeRow = createButton(() => styles.row)
const emptyEntries: WorkingTreeEntry[] = []

export function WorkspaceTree({
  projectName,
  client,
  root,
  repository,
  target,
  tree,
  workspaceRevision,
  panelWidth,
  local,
  onOpen,
  standalone = false,
  persistence,
  revealSelection,
}: {
  projectName?: string
  client: WakuClient
  root: string
  repository: string | null
  target: GitFileTarget
  tree: WorkspaceTreeState
  workspaceRevision: number
  panelWidth: number
  local: boolean
  onOpen: (target: GitFileTarget) => void
  standalone?: boolean
  persistence?: { scope: string | null; task: string; privateTask: boolean }
  revealSelection?: number
}) {
  const locale = useContext(DesktopLanguage)
  useWorkspaceTreePersistence(
    tree,
    persistence?.scope ?? null,
    persistence?.task ?? '',
    root,
    persistence?.privateTask ?? true,
  )
  const list = useRef<VirtualListHandle>(null)
  const scope = useMemo(() => ({ client, root, tree }), [client, root, tree])
  const treeId = useId()
  const treeElement = useRef<HTMLDivElement>(null)
  const clickingRow = useRef(false)
  const viewport = useMemo(() => workspaceTreeViewport(tree), [tree])
  const [cursorState, setCursorState] = useState<{ scope: typeof scope; path: string } | null>(null)
  const cursorPath = cursorState?.scope === scope ? cursorState.path : null
  const [focused, setFocused] = useState(false)
  const { expanded, width } = useSyncExternalStore(
    tree.subscribe,
    tree.getSnapshot,
    tree.getSnapshot,
  )
  const displayedWidth = fittedTreeWidth(panelWidth, width)
  const [result, setResult] = useState<{
    scope: typeof scope
    entries: WorkingTreeEntry[]
    loading: boolean
    error: string | null
  } | null>(null)
  const current = result?.scope === scope ? result : null
  const entries = current?.entries ?? emptyEntries
  const loading = current?.loading ?? true
  const error = current?.error ?? null
  const [revision, setRevision] = useState(0)
  const { menu, keyboardActions, actionMessage } = useWorkspaceMenu(client, root, local, {
    entries: loading || error ? null : entries,
  })
  const [popup, setPopup] = useState<{
    entry: WorkingTreeEntry
    anchor: HTMLElement
  } | null>(null)
  useEffect(() => {
    let active = true
    setResult((previous) => ({
      scope,
      entries: previous?.scope === scope ? previous.entries : emptyEntries,
      loading: true,
      error: null,
    }))
    void readWorkspaceTree(client, root, expanded)
      .then((value) => {
        if (active) setResult({ scope, entries: value, loading: false, error: null })
      })
      .catch((cause) => {
        if (active)
          setResult({
            scope,
            entries: emptyEntries,
            loading: false,
            error: cause instanceof Error ? cause.message : 'Could not load the file tree.',
          })
      })
    return () => {
      active = false
    }
  }, [scope, client, root, expanded, revision, workspaceRevision])
  const name =
    projectName ||
    root
      .replace(/[\\/]+$/, '')
      .split(/[\\/]/)
      .pop() || root
  function entryTarget(entry: WorkingTreeEntry) {
    const path = isWindowsWorkspacePath(root)
      ? entry.relativePath.replace(/\\/g, '/')
      : entry.relativePath
    return fileFinderTarget(root, repository, path)
  }
  function isSelected(entry: WorkingTreeEntry) {
    if (entry.isDir) return false
    const file = entryTarget(entry)
    return file.path === target.path && file.root === target.root
  }
  function restorePosition() {
    if (loading || error || !list.current) return
    const y = viewport.resolve(entries.length, revealSelection, () => entries.findIndex(isSelected))
    if (y !== null) list.current.scrollTo({ y, animated: false })
  }
  useEffect(restorePosition, [
    viewport,
    entries,
    loading,
    error,
    revealSelection,
    repository,
    root,
    target.path,
    target.root,
  ])
  const cursor = entries.findIndex((entry) => entry.absolutePath === cursorPath)
  const activeIndex = cursor >= 0 ? cursor : Math.max(0, entries.findIndex(isSelected))
  const activeEntry = entries[activeIndex]
  const menuTarget = treeMenuTarget(activeEntry, local, loading, error)
  const menuOpen = popup && popup.entry === menuTarget
  function closeMenu(restore: boolean) {
    setPopup(null)
    if (restore) treeElement.current?.focus()
  }
  useEffect(() => {
    if (popup && !menuOpen) closeMenu(true)
  }, [popup, menuOpen])
  const rowId = (index: number) => `${treeId}-${index}`
  function moveCursor(index: number) {
    const entry = entries[index]
    if (!entry) return
    setCursorState({ scope, path: entry.absolutePath })
    const viewPosition = reviewRowAlignment(index, TREE_ROW_HEIGHT, viewport)
    if (viewPosition !== null) list.current?.scrollToIndex({ index, animated: false, viewPosition })
  }
  function activate(entry: WorkingTreeEntry) {
    if (entry.isDir) tree.toggle(entry.absolutePath)
    else onOpen(entryTarget(entry))
  }
  function renderRow(entry: WorkingTreeEntry, index: number) {
    const selected = isSelected(entry)
    const row = (
      <TreeRow
        type="button"
        id={rowId(index)}
        role="treeitem"
        tabIndex={-1}
        aria-level={entry.depth + 1}
        aria-selected={entry.isDir ? undefined : selected}
        data-cursor={focused && index === activeIndex ? 'true' : undefined}
        disabled={loading || Boolean(error)}
        aria-current={selected ? 'true' : undefined}
        aria-expanded={entry.isDir ? entry.expanded : undefined}
        style={{ paddingLeft: `${8 + entry.depth * 16}px` }}
        onMouseDown={(event) => {
          if (event.button === 0) event.preventDefault()
        }}
        onClick={() => {
          setCursorState({ scope, path: entry.absolutePath })
          clickingRow.current = true
          treeElement.current?.focus()
          clickingRow.current = false
          activate(entry)
        }}
      >
        {entry.isDir ? (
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
            <path d={entry.expanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
          </svg>
        ) : (
          <span className={styles.spacer} />
        )}
        {!entry.isDir && <FileTypeIcon name={entry.name} />}
        <span className={styles.name}>{entry.name}</span>
      </TreeRow>
    )
    return menu(entry, row, { disabled: loading || Boolean(error), treeRow: true })
  }
  return (
    <aside
      className={styles.panel}
      style={{ width: standalone ? '100%' : `${displayedWidth}px` }}
      aria-label={desktopText(locale, 'files.workspace_files')}
    >
      {!standalone && (
        <TreeResize
          label={desktopText(locale, 'files.resize_tree')}
          minimum={TREE_MIN_WIDTH}
          maximum={treeWidthLimit(panelWidth)}
          displayedWidth={displayedWidth}
          setWidth={tree.setWidth}
        />
      )}
      <div className={styles.header}>
        <svg
          className={styles.folder}
          width="13"
          height="13"
          viewBox="0 0 12 12"
          fill="none"
          stroke="currentColor"
          strokeWidth="1"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <g transform="translate(1, 1.5)">
            <path d="M10,6.85000818 L10,3.35494282 C10,2.33048619 9.16951381,1.5 8.14505718,1.5 L8.03890551,1.5 L6.05,1.5 C5.7101663,1.50333179 5.39190119,1.33384149 5.205,1.05 L4.8,0.45 C4.61503877,0.169139834 4.30129316,0 3.965,0 L1.81759157,0 L1.71665232,0 C0.768571421,0 0,0.768571421 0,1.71665232 L0,6.90140835 C0,7.78428614 0.715713862,8.5 1.59859165,8.5 L1.91421906,8.5 L8.21981383,8.5 L8.35000818,8.5 C9.2612735,8.5 10,7.7612735 10,6.85000818 Z" />
            <path d="M2.5,4 L3.67710485,4 L7.95387436,4 L8.2,4 C9.19411255,4 10,4.80588745 10,5.8 L10,6.16435612" />
          </g>
        </svg>
        <span className={styles.title}>{name}</span>
      </div>
      {error && (
        <p className={styles.status} role="alert">
          {error}
          <button type="button" onClick={() => setRevision((value) => value + 1)}>
            {desktopText(locale, 'common.retry')}
          </button>
        </p>
      )}
      {actionMessage && (
        <p className={styles.status} role="status">
          {actionMessage}
        </p>
      )}
      {loading && !entries.length && (
        <p className={styles.status} role="status">
          {desktopText(locale, 'files.loading')}
        </p>
      )}
      <div
        ref={treeElement}
        className={styles.tree}
        role="tree"
        aria-label={desktopText(locale, 'git_panel.files')}
        tabIndex={0}
        aria-activedescendant={activeEntry ? rowId(activeIndex) : undefined}
        onFocus={(event) => {
          if (event.target !== event.currentTarget) return
          setFocused(true)
          if (!clickingRow.current && !loading && !error) moveCursor(activeIndex)
        }}
        onBlur={() => setFocused(false)}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget || event.defaultPrevented ||
              event.nativeEvent.isComposing || event.metaKey || event.ctrlKey || event.altKey ||
              !activeEntry || loading || error) return
          if (menuTarget && opensRowMenu(event, event.nativeEvent.isComposing)) {
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat && !popup) {
              // Virtualized rows may have scrolled offscreen. Keep the menu
              // attached to the tree in that case, never to another file.
              const row = event.currentTarget.querySelector('[data-cursor="true"]') as HTMLElement | null
              setPopup({ entry: menuTarget, anchor: row ?? event.currentTarget })
            }
            return
          }
          switch (event.key) {
            case 'ArrowUp':
              moveCursor(Math.max(0, activeIndex - 1))
              break
            case 'ArrowDown':
              moveCursor(Math.min(entries.length - 1, activeIndex + 1))
              break
            case 'Home':
              moveCursor(0)
              break
            case 'End':
              moveCursor(entries.length - 1)
              break
            case 'ArrowRight':
              if (activeEntry.isDir) {
                if (!activeEntry.expanded) activate(activeEntry)
                else if ((entries[activeIndex + 1]?.depth ?? 0) > activeEntry.depth)
                  moveCursor(activeIndex + 1)
              }
              break
            case 'ArrowLeft':
              if (activeEntry.isDir && activeEntry.expanded) activate(activeEntry)
              else {
                for (let index = activeIndex - 1; index >= 0; index--) {
                  if (entries[index]!.depth < activeEntry.depth) {
                    moveCursor(index)
                    break
                  }
                }
              }
              break
            case 'Enter':
            case ' ':
              activate(activeEntry)
              break
            default: return
          }
          event.preventDefault()
          event.stopPropagation()
        }}
      >
        <VirtualList
          ref={list}
          items={entries}
          itemKey={(entry) => entry.absolutePath}
          renderItem={renderRow}
          estimatedRowHeight={TREE_ROW_HEIGHT}
          onViewportLayout={(size) => {
            viewport.height = size.height
            restorePosition()
          }}
          onContentLayout={(size) => {
            viewport.content = size.height
            restorePosition()
          }}
          onScroll={(event) => viewport.scroll(event.offset.y)}
          style={{ flex: 1, minHeight: 0 }}
        />
      </div>
      {menuOpen && (
        <KeyboardMenuPopup
          anchor={popup.anchor}
          label={popup.entry.relativePath}
          actions={keyboardActions(popup.entry)}
          close={closeMenu}
        />
      )}
    </aside>
  )
}
