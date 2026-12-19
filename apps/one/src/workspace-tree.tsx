import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { VirtualList } from 'one/ui'
import { useEffect, useState } from 'react'
import { fileFinderTarget, isWindowsWorkspacePath } from './file-finder-search'
import type { GitFileTarget } from './git-file-content'
import { fileTreeParents, readWorkspaceTree } from './workspace-tree-data'
import styles from './workspace-tree.style'

const TreeRow = createButton(() => styles.row)

export function WorkspaceTree({
  client,
  root,
  repository,
  target,
  onOpen,
}: {
  client: WakuClient
  root: string
  repository: string | null
  target: GitFileTarget
  onOpen: (target: GitFileTarget) => void
}) {
  const [expanded, setExpanded] = useState<string[]>(() =>
    fileTreeParents(root, repository, target),
  )
  const [entries, setEntries] = useState<WorkingTreeEntry[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  useEffect(() => {
    const parents = fileTreeParents(root, repository, target)
    setExpanded((current) => {
      const next = [...new Set([...current, ...parents])]
      return next.length === current.length ? current : next
    })
  }, [root, repository, target.path, target.root])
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
  }, [client, root, expanded, revision])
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
    return (
      <TreeRow
        type="button"
        disabled={loading || Boolean(error)}
        aria-current={selected ? 'true' : undefined}
        aria-expanded={entry.isDir ? entry.expanded : undefined}
        style={{ paddingLeft: `${8 + entry.depth * 16}px` }}
        onClick={() => {
          if (!entry.isDir) return onOpen(file)
          setExpanded((current) =>
            current.includes(entry.absolutePath)
              ? current.filter((path) => path !== entry.absolutePath)
              : [...current, entry.absolutePath],
          )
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
        {!entry.isDir && (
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
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z" />
            <path d="M14 2v6h6" />
          </svg>
        )}
        <span className={styles.name}>{entry.name}</span>
      </TreeRow>
    )
  }
  return (
    <aside className={styles.panel} aria-label="Project files">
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
      {loading && !entries.length && (
        <p className={styles.status} role="status">
          Loading files…
        </p>
      )}
      <VirtualList
        items={entries}
        itemKey={(entry) => entry.absolutePath}
        renderItem={renderRow}
        estimatedRowHeight={30}
        style={{ flex: 1, minHeight: 0 }}
      />
    </aside>
  )
}
