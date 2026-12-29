import { commandIcons } from './command-icons'
import { GitColumnHeader } from './git-column-header'
import { gitColumnWidths, gitColumns, type ColumnWidths, type GitColumn } from './git-columns'
import { useSnapshot } from 'onyxia/valtio'
import { repositoryRemotes } from './git-settings-remotes'
import { useState, useMemo, useEffect, useContext, useRef, useLayoutEffect, type ReactNode } from 'react'
import { One } from 'one'
import { VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession, WakuClient } from '@waku/client'
import type { ShareProject } from './friend-sharing'
import { DesktopLanguage, desktopText } from './desktop-language'
import { sidebarAge } from './sidebar-age'
import { appearanceIcons as icons } from './appearance-icons'
import { GitActionIcon } from './git-action-icon'
import {
  readGitSettings,
  visibleGitRows,
  selectGitRow,
  type GitRow,
  type GitSelection,
  type GitTab,
} from './git-settings'
import styles from './git-settings-page.style'

const Action = createButton(() => styles.action)
const Remote = createButton(() => styles.remote)
const Row = createButton(() => styles.line)
const tabs = ['worktrees', 'branches'] as const
export type GitContext = {
  projects: readonly ShareProject[]
  selected?: string | null
  tasks: readonly AgentSession[]
}

export function GitSettingsPage({
  context,
  client,
}: {
  context: GitContext
  client: WakuClient | null
}) {
  const locale = useContext(DesktopLanguage)
  const [chosen, choose] = useState(context.selected)
  const project = context.projects.find((p) => p.id === chosen) ?? context.projects[0]
  const [tabById, setTab] = useState<Record<string, GitTab>>({})
  const [sizes, setSizes] = useState<Record<string, ColumnWidths>>({})
  const [filters, setFilters] = useState<Record<string, string>>({})
  const focusFilter = useRef(false)
  if (!project)
    return (
      <div className={styles.empty}>
        <GitActionIcon name="branch" />
        {desktopText(locale, 'settings.git_no_projects')}
      </div>
    )
  const tab = tabById[project.id] ?? 'worktrees'
  const scope = JSON.stringify([project.id, project.path, tab])
  const header = (
    <div className={styles.toolbar}>
      <select
        aria-label={desktopText(locale, 'settings.git')}
        value={project.id}
        onChange={(event) => choose(event.target.value)}
      >
        {context.projects.map((p) => (
          <option key={p.id} value={p.id}>
            {p.name || p.path}
          </option>
        ))}
      </select>
      {tabs.map((item) => (
        <Action
          key={item}
          aria-pressed={item === tab}
          onClick={() => {
            if (item === tab) return
            focusFilter.current = true
            setTab((prev) => ({ ...prev, [project.id]: item }))
          }}
        >
          {desktopText(locale, `projects.tab_${item}`)}
        </Action>
      ))}
    </div>
  )
  return (
    <RepositoryRows
      key={scope}
      header={header}
      widths={gitColumnWidths(tab, sizes[scope])}
      resize={(column, width) =>
        setSizes((previous) => ({ ...previous, [scope]: { ...previous[scope], [column]: width } }))
      }
      focusFilter={focusFilter}
      filter={filters[scope] ?? ''}
      setFilter={(value) => setFilters((prev) => ({ ...prev, [scope]: value }))}
      client={client}
      project={project.id}
      cwd={project.path}
      tab={tab}
      tasks={context.tasks}
    />
  )
}

function RepositoryRows({
  header,
  widths,
  resize,
  focusFilter,
  filter,
  setFilter,
  client,
  project,
  cwd,
  tab,
  tasks,
}: {
  header: ReactNode
  widths: ColumnWidths
  resize(column: GitColumn, width: number): void
  focusFilter: { current: boolean }
  filter: string
  setFilter(value: string): void
  client: WakuClient | null
  project: string
  cwd: string
  tab: GitTab
  tasks: readonly AgentSession[]
}) {
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const input = useRef<HTMLInputElement>(null)
  useLayoutEffect(() => {
    if (!focusFilter.current) return
    focusFilter.current = false
    input.current?.focus()
  }, [focusFilter])
  const remotes = useMemo(() => repositoryRemotes(client, project, cwd), [client, project, cwd])
  const remoteState = useSnapshot(remotes.state)
  const expanded = useMemo(() => new Set(remoteState.expanded), [remoteState.expanded])
  const remoteRevision = remoteState.revision
  const [selection, select] = useState<GitSelection>({ keys: new Set() })
  const [revision, refresh] = useState(0)
  const [result, update] = useState<{
    client: WakuClient
    revision: number
    rows: GitRow[] | null | 'failed'
  }>()
  const [copyError, setCopyError] = useState(false)
  const connected = !!client?.connected
  useEffect(() => {
    if (!client || !connected) {
      update(undefined)
      return
    }
    let current = true
    readGitSettings(client, cwd, tab).then(
      (rows) => {
        if (!current) return
        update({ client, revision, rows })
        const present = new Set(rows?.map((row) => row.key))
        select((previous) => ({
          keys: new Set([...previous.keys].filter((key) => present.has(key))),
          anchor: previous.anchor && present.has(previous.anchor) ? previous.anchor : undefined,
        }))
      },
      () => {
        if (current) update({ client, revision, rows: 'failed' })
      },
    )
    return () => {
      current = false
    }
  }, [client, connected, cwd, tab, revision, remoteRevision])
  const rows = !connected
    ? 'failed'
    : result?.client === client && result?.revision === revision
      ? result.rows
      : undefined
  const visible = useMemo(
    () => (Array.isArray(rows) ? visibleGitRows(rows, filter, expanded) : []),
    [rows, filter, expanded],
  )
  const keys = useMemo(
    () => visible.filter((row) => row.kind !== 'remote').map((row) => row.key),
    [visible],
  )
  const chosen = useMemo(
    () => visible.filter((row) => row.kind !== 'remote' && selection.keys.has(row.key)),
    [visible, selection],
  )
  const counts = useMemo(() => {
    const counts = new Map<string, number>()
    if (tab === 'worktrees')
      for (const task of tasks)
        if (task.archived_at == null && task.workspace?.kind === 'worktree') {
          const path = task.workspace.path
          counts.set(path, (counts.get(path) ?? 0) + 1)
        }
    return counts
  }, [tasks, tab])
  async function copy() {
    const text = chosen
      .map((row) =>
        row.kind === 'worktree'
          ? row.entry.path
          : row.kind === 'branch'
            ? (row.entry.remote ? row.entry.remote + '/' : '') + row.entry.name
            : '',
      )
      .join('\n')
    if (!text) return
    try {
      setCopyError(!(await One.Clipboard.setString(text)))
    } catch {
      setCopyError(true)
    }
  }
  const clear = () => select({ keys: new Set() })
  const worktrees = tab === 'worktrees'
  const label = t(`projects.filter_${tab}`)
  const reload = () => refresh((n) => n + 1)
  return (
    <div
      className={styles.page}
      onKeyDown={(event) => {
        if (event.isComposing || event.altKey) return
        const command = event.metaKey || event.ctrlKey
        const key = event.key.toLowerCase()
        if (command && key === 'f') {
          input.current?.focus()
          input.current?.select()
        } else if (key === 'escape' && event.target === input.current && filter) setFilter('')
        else if (key === 'escape' && selection.keys.size) clear()
        else if (command && key === 'a' && event.target !== input.current)
          select((previous) => ({ ...previous, keys: new Set([...previous.keys, ...keys]) }))
        else if (command && key === 'c' && event.target !== input.current && chosen.length) void copy()
        else return
        event.preventDefault()
        event.stopPropagation()
      }}
    >
      {header}
      <div className={styles.toolbar}>
        <input
          ref={input}
          aria-label={label}
          placeholder={label}
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
        />
        <Action aria-label={t('common.refresh')} onClick={reload}>
          {icons.refresh(14)}
        </Action>
      </div>
      {!visible.length ? (
        <div className={styles.empty}>
          {rows === 'failed' ? (
            <Action onClick={reload}>{t('common.retry')}</Action>
          ) : rows === undefined ? (
            <>
              <GitActionIcon name="loading" />
              {t('github.loading')}
            </>
          ) : rows === null ? (
            t('projects.not_a_repo')
          ) : (
            t(`projects.no_${tab}`)
          )}
        </div>
      ) : (
        <>
          <div className={styles.line} data-heading="true">
            <div className={styles.icon} />
            {gitColumns[tab].map((col) => (
              <GitColumnHeader
                key={col}
                label={t(`projects.col_${col}`)}
                width={widths[col]}
                resize={(value) => resize(col, value)}
              />
            ))}
          </div>
          <VirtualList
            items={visible}
            estimatedRowHeight={30}
            itemKey={(row) => row.key}
            style={styles.list}
            renderItem={(row) => {
              if (row.kind === 'remote')
                return (
                  <Remote
                    aria-expanded={row.expanded}
                    aria-busy={remoteState.fetching.includes(row.remote)}
                    onClick={() => void remotes.toggle(row.remote)}
                  >
                    {row.expanded ? icons.expand(10) : icons.chevron(10)}
                    {icons.globe(12)}
                    <span>{row.remote}</span>
                    {row.count}
                    {remoteState.fetching.includes(row.remote) && (
                      <GitActionIcon name="loading" size={11} />
                    )}
                  </Remote>
                )
              const updated = row.entry.lastCommitAt
              return (
                <Row
                  aria-pressed={selection.keys.has(row.key)}
                  onClick={(event) => select(selectGitRow(selection, keys, row.key, event))}
                >
                  <div className={styles.icon}>
                    {row.kind === 'worktree' ? commandIcons.folder(13) : commandIcons.git_branch(13)}
                  </div>
                  {row.kind === 'worktree' ? (
                    <>
                      <span className={styles.name}>
                        {row.entry.path.split(/[\\/]/).filter(Boolean).at(-1) ?? row.entry.path}
                        {row.entry.isMain && (
                          <span className={styles.badge}>{t('projects.main_checkout')}</span>
                        )}
                      </span>
                      <span style={{ width: widths.branch }}>
                        {row.entry.branch ? (
                          <span className={styles.badge}>{row.entry.branch}</span>
                        ) : (
                          '@' + row.entry.head.slice(0, 7)
                        )}
                      </span>
                      <span style={{ width: widths.changes }} className={styles.changes}>
                        {!!row.entry.dirtyFiles && (
                          <>
                            {icons.dirty(10)}
                            {row.entry.dirtyFiles}
                          </>
                        )}
                      </span>
                      <span style={{ width: widths.tasks }}>{counts.get(row.entry.path)}</span>
                    </>
                  ) : (
                    <>
                      <span className={styles.name}>
                        {row.entry.remote && row.entry.remote + '/'}
                        {row.entry.name}
                        {row.entry.checkedOutIn && (
                          <span
                            aria-label={desktopText(locale, 'projects.checked_out_in', {
                              path: row.entry.checkedOutIn,
                            })}
                          >
                            {icons.folderOpen(11)}
                          </span>
                        )}
                      </span>
                      <span style={{ width: widths.pull_request }} />
                      <span style={{ width: widths.divergence }} className={styles.divergence}>
                        {!!(row.entry.ahead || row.entry.behind) && (
                          <>
                            {icons.ahead(12)}
                            {row.entry.ahead ?? 0}
                            {icons.behind(12)}
                            {row.entry.behind ?? 0}
                          </>
                        )}
                      </span>
                      <span className={styles.flexible}>{row.entry.lastCommitSubject}</span>
                    </>
                  )}
                  <span style={{ width: widths.updated }}>
                    {updated != null && sidebarAge(updated * 1000, Date.now(), locale)}
                  </span>
                </Row>
              )
            }}
          />
        </>
      )}
      {!!chosen.length && (
        <div className={styles.toolbar}>
          {desktopText(locale, 'projects.selected_count', { count: chosen.length })}
          <Action onClick={clear}>{t('projects.clear_selection')}</Action>
          <Action onClick={() => void copy()}>
            {t(
              worktrees
                ? chosen.length === 1
                  ? 'projects.copy_path'
                  : 'projects.copy_paths'
                : 'projects.copy_branch_name',
            )}
          </Action>
          {copyError && <span role="alert">Could not copy to clipboard.</span>}
        </div>
      )}
    </div>
  )
}
