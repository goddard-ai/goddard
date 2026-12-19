import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { One, type VirtualListHandle } from 'one'
import { ContextMenu, VirtualList } from 'one/ui'
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { fileFinderTarget, isWindowsWorkspacePath } from './file-finder-search'
import type { GitFileTarget } from './git-file-content'
import { readWorkspaceTree } from './workspace-tree-data'
import type { WorkspaceTreeState } from './workspace-tree-state'
import { fittedTreeWidth, TREE_MIN_WIDTH, treeWidthLimit } from './workspace-tree-width'
import { readWorkspaceFileForCopy } from './workspace-tree-actions'
import { revealWorkspacePath, saveWorkspacePathAs } from './workspace-tree-actions.macos'
import {
  detectWorkspaceOpenApps,
  openWorkspacePathInApp,
  type WorkspaceOpenApp,
} from './workspace-open-in.macos'
import { FileTypeIcon } from './file-type-icon-view'
import styles from './workspace-tree.style'

const TreeRow = createButton(() => styles.row)

export function WorkspaceTree({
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
  revealSelection,
}: {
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
  revealSelection?: string
}) {
  const list = useRef<VirtualListHandle>(null)
  const revealed = useRef<string | null>(null)
  const { expanded, width } = useSyncExternalStore(
    tree.subscribe,
    tree.getSnapshot,
    tree.getSnapshot,
  )
  const displayedWidth = fittedTreeWidth(panelWidth, width)
  const drag = useRef<{ pointerId: number; x: number; width: number } | null>(null)
  const [entries, setEntries] = useState<WorkingTreeEntry[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const [actionMessage, setActionMessage] = useState<string | null>(null)
  const [openApps, setOpenApps] = useState<{
    apps: WorkspaceOpenApp[]
    preferred?: WorkspaceOpenApp
  }>({ apps: [] })
  const actionGeneration = useRef(0)
  useEffect(() => {
    if (!local) return
    try {
      setOpenApps(detectWorkspaceOpenApps())
    } catch {
      setOpenApps({ apps: [] })
    }
  }, [local])
  useEffect(
    () => () => {
      actionGeneration.current++
    },
    [client, root],
  )
  useEffect(() => {
    if (!actionMessage) return
    const timer = setTimeout(() => setActionMessage(null), 2000)
    return () => clearTimeout(timer)
  }, [actionMessage])
  async function copyEntry(entry: WorkingTreeEntry, contents: boolean) {
    const generation = ++actionGeneration.current
    setActionMessage(null)
    try {
      const text = contents
        ? await readWorkspaceFileForCopy(client, root, entry.relativePath)
        : entry.absolutePath
      if (generation !== actionGeneration.current) return
      if (!(await One.Clipboard.setString(text))) throw new Error('Could not copy to clipboard.')
      if (generation === actionGeneration.current) setActionMessage('Copied')
    } catch (cause) {
      if (generation === actionGeneration.current)
        setActionMessage(cause instanceof Error ? cause.message : 'Could not copy.')
    }
  }
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void readWorkspaceTree(client, root, expanded)
      .then((value) => {
        if (active) setEntries(value)
      })
      .catch((cause) => {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not load the file tree.')
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [client, root, expanded, revision, workspaceRevision])
  useEffect(() => {
    if (!revealSelection || loading || error || revealed.current === revealSelection) return
    const index = entries.findIndex((entry) => {
      if (entry.isDir) return false
      const path = isWindowsWorkspacePath(root)
        ? entry.relativePath.replace(/\\/g, '/')
        : entry.relativePath
      const file = fileFinderTarget(root, repository, path)
      return file.path === target.path && file.root === target.root
    })
    if (index < 0) return
    list.current?.scrollToIndex({ index, animated: false })
    revealed.current = revealSelection
  }, [entries, error, loading, revealSelection, repository, root, target.path, target.root])
  const name =
    root
      .replace(/[\\/]+$/, '')
      .split(/[\\/]/)
      .pop() || root
  function renderRow(entry: WorkingTreeEntry) {
    const path = isWindowsWorkspacePath(root)
      ? entry.relativePath.replace(/\\/g, '/')
      : entry.relativePath
    const file = fileFinderTarget(root, repository, path)
    const selected = !entry.isDir && file.path === target.path && file.root === target.root
    const row = (
      <TreeRow
        type="button"
        disabled={loading || Boolean(error)}
        aria-current={selected ? 'true' : undefined}
        aria-expanded={entry.isDir ? entry.expanded : undefined}
        style={{ paddingLeft: `${8 + entry.depth * 16}px` }}
        onClick={() => {
          if (!entry.isDir) return onOpen(file)
          tree.toggle(entry.absolutePath)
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
    if (!local) return row
    return (
      <ContextMenu.Root>
        <ContextMenu.Trigger>{row}</ContextMenu.Trigger>
        <ContextMenu.Popup className={styles.menu}>
          {openApps.preferred && (
            <ContextMenu.Item
              className={styles.menuItem}
              label={`Open in ${openApps.preferred.label}`}
              onClick={() => {
                const app = openApps.preferred
                if (app)
                  void openWorkspacePathInApp(entry.absolutePath, app).catch(() =>
                    setActionMessage('Could not open the file.'),
                  )
              }}
            >
              <img className={styles.appIcon} src={openApps.preferred.icon} alt="" />
              Open in {openApps.preferred.label}
            </ContextMenu.Item>
          )}
          {openApps.apps.length > 0 && (
            <>
              <ContextMenu.SubmenuRoot>
                <ContextMenu.SubmenuTrigger className={styles.menuItem}>
                  Open With
                  <svg
                    className={styles.submenuArrow}
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="m9 6 6 6-6 6" />
                  </svg>
                </ContextMenu.SubmenuTrigger>
                <ContextMenu.Popup className={styles.menu}>
                  {openApps.apps.map((app) => (
                    <ContextMenu.Item
                      key={app.id}
                      label={app.label}
                      className={styles.menuItem}
                      onClick={() =>
                        void openWorkspacePathInApp(entry.absolutePath, app).catch(() =>
                          setActionMessage('Could not open the file.'),
                        )
                      }
                    >
                      <img className={styles.appIcon} src={app.icon} alt="" />
                      {app.label}
                    </ContextMenu.Item>
                  ))}
                </ContextMenu.Popup>
              </ContextMenu.SubmenuRoot>
              <ContextMenu.Separator className={styles.menuSeparator} />
            </>
          )}
          {!entry.isDir && (
            <ContextMenu.Item
              className={styles.menuItem}
              disabled={loading || Boolean(error)}
              onClick={() => {
                const generation = actionGeneration.current
                void saveWorkspacePathAs(entry.absolutePath, entry.name).catch((cause) => {
                  if (generation === actionGeneration.current)
                    setActionMessage(
                      cause instanceof Error ? cause.message : 'Could not save the file.',
                    )
                })
              }}
            >
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <path d="m7 10 5 5 5-5" />
                <path d="M12 15V3" />
              </svg>
              Save As…
            </ContextMenu.Item>
          )}
          <ContextMenu.Item
            className={styles.menuItem}
            disabled={loading || Boolean(error)}
            onClick={() => void copyEntry(entry, false)}
          >
            Copy path
          </ContextMenu.Item>
          {!entry.isDir && (
            <ContextMenu.Item
              className={styles.menuItem}
              disabled={loading || Boolean(error)}
              onClick={() => void copyEntry(entry, true)}
            >
              Copy file contents
            </ContextMenu.Item>
          )}
          <ContextMenu.Item
            className={styles.menuItem}
            disabled={loading || Boolean(error)}
            onClick={() => {
              try {
                revealWorkspacePath(entry.absolutePath)
              } catch (cause) {
                setActionMessage(cause instanceof Error ? cause.message : 'Could not reveal file.')
              }
            }}
          >
            Reveal in Finder
          </ContextMenu.Item>
        </ContextMenu.Popup>
      </ContextMenu.Root>
    )
  }
  return (
    <aside
      className={styles.panel}
      style={{ width: standalone ? '100%' : `${displayedWidth}px` }}
      aria-label="Project files"
    >
      {!standalone && (
        <div
          className={styles.resize}
          role="separator"
          tabIndex={0}
          aria-label="Resize file tree"
          aria-orientation="vertical"
          aria-valuemin={TREE_MIN_WIDTH}
          aria-valuemax={treeWidthLimit(panelWidth)}
          aria-valuenow={displayedWidth}
          onPointerDown={(event) => {
            if (event.button !== 0) return
            event.preventDefault()
            drag.current = {
              pointerId: event.pointerId,
              x: event.clientX,
              width: displayedWidth,
            }
            event.currentTarget.setPointerCapture(event.pointerId)
          }}
          onPointerMove={(event) => {
            const current = drag.current
            if (current?.pointerId === event.pointerId)
              tree.setWidth(
                fittedTreeWidth(panelWidth, current.width - (event.clientX - current.x)),
              )
          }}
          onPointerUp={(event) => {
            if (drag.current?.pointerId === event.pointerId) drag.current = null
          }}
          onPointerCancel={(event) => {
            if (drag.current?.pointerId === event.pointerId) drag.current = null
          }}
          onLostPointerCapture={() => {
            drag.current = null
          }}
          onKeyDown={(event) => {
            let next: number
            if (event.key === 'ArrowLeft') next = displayedWidth + 10
            else if (event.key === 'ArrowRight') next = displayedWidth - 10
            else if (event.key === 'Home') next = TREE_MIN_WIDTH
            else if (event.key === 'End') next = treeWidthLimit(panelWidth)
            else return
            event.preventDefault()
            event.stopPropagation()
            tree.setWidth(fittedTreeWidth(panelWidth, next))
          }}
        />
      )}
      <div className={styles.header}>
        <svg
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
            Retry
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
          Loading files…
        </p>
      )}
      <VirtualList
        ref={list}
        items={entries}
        itemKey={(entry) => entry.absolutePath}
        renderItem={renderRow}
        estimatedRowHeight={30}
        style={{ flex: 1, minHeight: 0 }}
      />
    </aside>
  )
}
