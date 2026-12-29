import { gitSettingsKey } from './git-shortcuts'
import { useGitShortcuts } from './use-git-shortcuts'
import { GitCleanupDialog } from './git-cleanup-dialog'
import {
  applyGitCleanup,
  cleanupLabel,
  gitCleanup,
  pruneGitWorktrees,
  type GitCleanup,
} from './git-settings-cleanup'
import { openProjectInApp, useWorkspaceOpenApps, type WorkspaceOpenApp } from './workspace-open-in.macos'
import { workspaceOpenActions } from './workspace-menu-actions'
import { GitRowMenu, type GitMenuEntry } from './git-row-menu'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import {
  createGitCheckout,
  startGitDraft,
  rowRef,
  type GitDraft,
  type RepositoryEntry,
} from './git-settings-actions'
import type { WorktreeOptions } from './draft-workspace'
import { commandIcons } from './command-icons'
import { GitColumnHeader } from './git-column-header'
import { gitColumnWidths, gitColumns, type ColumnWidths, type GitColumn } from './git-columns'
import { useSnapshot } from 'onyxia/valtio'
import { repositoryRemotes } from './git-settings-remotes'
import {
  useCallback,
  useState,
  useMemo,
  useEffect,
  useContext,
  useRef,
  useLayoutEffect,
  type ReactNode,
} from 'react'
import { One } from 'one'
import { Tooltip, VirtualList } from 'one/ui'
import { NSWorkspace } from 'one/macos/AppKit'
import { branchPullRequests } from './git-branch-pulls'
import { requestClass } from './sidebar-pull-request'
import rowStyles from './task-row.style'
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
  retainGitSelection,
  selectedGitRows,
  type GitRow,
  type GitSelection,
  type GitTab,
} from './git-settings'
import styles from './git-settings-page.style'

const BulkAction = createButton(() => styles.bulkAction)
const Action = createButton(() => styles.action)
const Remote = createButton(() => styles.remote)
const Row = createButton(() => styles.selectRow)
const PullLink = createButton(() => styles.pullLink)
const pullColors = {
  open: rowStyles.pullOpen,
  draft: rowStyles.pullDraft,
  closed: rowStyles.pullClosed,
  merged: rowStyles.pullMerged,
}
const tabs = ['worktrees', 'branches'] as const
export type GitContext = {
  daemon: string
  preferences: WorktreeOptions
  current(client: WakuClient, id: string, path: string): boolean
  start(id: string, draft: GitDraft): void
  notify(message: string): void
  githubBrowser: boolean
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
  const tab = project ? (tabById[project.id] ?? 'worktrees') : 'worktrees'
  const scope = JSON.stringify([context.daemon, project?.id, project?.path, tab])
  const [selections, setSelections] = useState<Record<string, GitSelection>>({})
  useLayoutEffect(() => setSelections({}), [client, client?.connected])
  const select = useCallback<React.Dispatch<React.SetStateAction<GitSelection>>>(
    (next) =>
      setSelections((previous) => ({
        ...previous,
        [scope]: typeof next === 'function' ? next(previous[scope] ?? { keys: new Set() }) : next,
      })),
    [scope],
  )
  if (!project)
    return (
      <div className={styles.empty}>
        <GitActionIcon name="branch" />
        {desktopText(locale, 'settings.git_no_projects')}
      </div>
    )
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
      selection={selections[scope] ?? { keys: new Set() }}
      select={select}
      context={context}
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
  context,
  header,
  selection,
  select,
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
  context: GitContext
  header: ReactNode
  selection: GitSelection
  select: React.Dispatch<React.SetStateAction<GitSelection>>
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
  const { githubBrowser } = context
  const input = useRef<HTMLInputElement>(null)
  const active = useRef(false)
  const running = useRef(false)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState('')
  const [confirm, setConfirm] = useState<{ client: WakuClient; plan: GitCleanup }>()
  useLayoutEffect(() => setConfirm(undefined), [client, client?.connected])
  useLayoutEffect(() => {
    active.current = true
    return () => {
      active.current = false
    }
  }, [])
  useLayoutEffect(() => {
    if (!focusFilter.current) return
    focusFilter.current = false
    input.current?.focus()
  }, [focusFilter])
  const remotes = useMemo(() => repositoryRemotes(client, project, cwd), [client, project, cwd])
  const remoteState = useSnapshot(remotes.state)
  const expanded = useMemo(() => new Set(remoteState.expanded), [remoteState.expanded])
  const remoteRevision = remoteState.revision
  const shortcuts = useGitShortcuts('GitSettingsPage', client)
  const [revision, refresh] = useState(0)
  const [result, update] = useState<{
    client: WakuClient
    revision: number
    rows: GitRow[] | null | 'failed'
  }>()
  const [copyError, setCopyError] = useState(false)
  const connected = !!client?.connected
  const openApps = useWorkspaceOpenApps(connected && context.daemon === 'local' && tab === 'worktrees')
  const [pulls, setPulls] = useState<{
    client: WakuClient
    byHead: Awaited<ReturnType<typeof branchPullRequests>>
  }>()
  useEffect(() => {
    if (!client || !connected || tab !== 'branches' || !githubBrowser) {
      setPulls(undefined)
      return
    }
    let current = true
    void branchPullRequests(client, cwd, githubBrowser).then((byHead) => {
      if (current) setPulls({ client, byHead })
    })
    return () => {
      current = false
    }
  }, [client, connected, cwd, tab, githubBrowser, revision, remoteRevision])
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
        select((previous) => retainGitSelection(previous, rows ?? []))
      },
      () => {
        if (current) update({ client, revision, rows: 'failed' })
      },
    )
    return () => {
      current = false
    }
  }, [client, connected, cwd, tab, revision, remoteRevision, select])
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
    () => (Array.isArray(rows) ? selectedGitRows(rows, selection) : []),
    [rows, selection],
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
  async function copy(targets = chosen) {
    const text = targets.map(rowRef).join('\n')
    if (!text) return
    try {
      setCopyError(!(await One.Clipboard.setString(text)))
    } catch {
      setCopyError(true)
    }
  }
  const bulk = useMemo(() => gitCleanup(chosen), [chosen])
  function ask(plan: GitCleanup | undefined) {
    if (plan && client?.connected && !running.current) setConfirm({ client, plan })
  }
  type ActionRequest =
    | GitCleanup
    | { kind: 'prune' }
    | { kind: 'start'; row: RepositoryEntry }
    | { kind: 'create'; row: Extract<RepositoryEntry, { kind: 'branch' }> }
  async function perform(action: ActionRequest) {
    if (!client || running.current) return
    const current = () => active.current && client.connected && context.current(client, project, cwd)
    if (!current()) return
    running.current = true
    setBusy(true)
    setFailure('')
    const scope = {
      client,
      cwd,
      current,
      projectId: project,
      id: project,
      name: project,
      daemon: context.daemon,
    }
    try {
      if (action.kind === 'remove' || action.kind === 'delete') {
        const failures = await applyGitCleanup(scope, action)
        if (failures.length) throw Error(failures.join('\n'))
      } else if (action.kind === 'prune') {
        await pruneGitWorktrees(scope)
      } else if (action.kind === 'create') {
        const created = await createGitCheckout(scope, action.row, context.preferences)
        if (created.lfs_skipped) context.notify(t('session.worktree_lfs_skipped'))
      } else {
        await startGitDraft(scope, action.row, (draft) => context.start(project, draft))
      }
    } catch (cause) {
      const error = cause instanceof Error ? cause.message : String(cause)
      const message =
        action.kind === 'create' ? desktopText(locale, 'errors.create_worktree', { error }) : error
      if (active.current) setFailure(message)
      else context.notify(message)
    } finally {
      running.current = false
      if (active.current) setBusy(false)
      if (current() && action.kind !== 'start') {
        if (action.kind === 'delete' || action.kind === 'remove') clear()
        refresh((value) => value + 1)
      }
    }
  }
  function menu(
    row: RepositoryEntry,
    targets: RepositoryEntry[],
    pull?: { url: string; number: number },
  ) {
    const items: GitMenuEntry[] = []
    if (targets.length === 1) {
      if (row.kind === 'branch') {
        const name = rowRef(row)
        items.push(
          {
            label: desktopText(locale, 'projects.new_worktree_from', { name }),
            icon: commandIcons.folder(14),
            disabled: busy,
            run: () => void perform({ kind: 'create', row }),
          },
          {
            label: desktopText(locale, 'projects.new_task_on', { name }),
            icon: commandIcons.plus(14),
            disabled: busy,
            run: () => void perform({ kind: 'start', row }),
          },
        )
        if (pull)
          items.push({
            label: desktopText(locale, 'projects.view_pull_request', { number: pull.number }),
            icon: icons.pull(14),
            run: () => NSWorkspace.shared.open(pull.url),
          })
      } else {
        items.push({
          label: t('projects.new_task_in_worktree'),
          icon: commandIcons.plus(14),
          disabled: busy || row.entry.isMain,
          run: () => void perform({ kind: 'start', row }),
        })
        if (context.daemon === 'local' && client) {
          const current = () =>
            active.current && client.connected && context.current(client, project, cwd)
          const path = row.entry.path
          if (openApps.apps.length) {
            const choices = workspaceOpenActions(locale, openApps, current, (app) => {
              void openProjectInApp(path, app).catch(() => {
                if (current()) setFailure('Could not open the worktree in ' + app.label + '.')
              })
            })
            const icon = (app: WorkspaceOpenApp) => (
              <img className={styles.appIcon} src={app.icon} alt="" />
            )
            items.push({
              label: t('projects.open_in'),
              submenu: choices.apps.map(({ app, run }) => ({ label: app.label, icon: icon(app), run })),
              keyboard: choices
                .keyboardApps()
                .map(({ app, label, run }) => ({ label, icon: icon(app), run })),
            })
          }
          items.push({
            label: t('projects.reveal_in_finder'),
            icon: icons.folderOpen(14),
            run: () => {
              if (current()) revealWorkspacePath(path)
            },
          })
        }
      }
    }
    items.push({
      label: t(
        row.kind === 'branch'
          ? 'projects.copy_branch_name'
          : targets.length === 1
            ? 'projects.copy_path'
            : 'projects.copy_paths',
      ),
      icon: <GitActionIcon name="copy" size={14} />,
      run: () => void copy(targets),
    })
    const plan = targets === chosen ? bulk : gitCleanup(targets)
    if (row.kind === 'worktree' || plan) {
      items.push({
        label: cleanupLabel(locale, row.kind === 'worktree', plan?.entries.length ?? targets.length),
        icon: commandIcons.trash(14),
        separatorBefore: true,
        disabled: busy || !plan,
        run: () => ask(plan),
      })
    }
    if (row.kind === 'worktree')
      items.push({
        label: t('projects.prune_stale'),
        disabled: busy,
        run: () => void perform({ kind: 'prune' }),
      })
    return items
  }
  const clear = () => select({ keys: new Set() })
  const worktrees = tab === 'worktrees'
  const label = t(`projects.filter_${tab}`)
  const reload = () => refresh((n) => n + 1)
  return (
    <div
      className={styles.page}
      onBlur={shortcuts.reset}
      onKeyDown={(event) => {
        if (confirm) return
        const action = gitSettingsKey(
          shortcuts,
          event,
          event.nativeEvent.isComposing,
          event.target === input.current,
          !!filter,
          selection.keys.size > 0,
        )
        if (!action) return
        if (action === 'focusFilter') {
          input.current?.focus()
          input.current?.select()
        } else if (action === 'clearFilter') setFilter('')
        else if (action === 'dismissSelection') clear()
        else if (action === 'selectRows')
          select((previous) => ({ ...previous, keys: new Set([...previous.keys, ...keys]) }))
        else if (action === 'copy') void copy()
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
        {busy && <GitActionIcon name="loading" />}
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
              const pull =
                row.kind === 'branch' && githubBrowser && pulls?.client === client
                  ? pulls?.byHead.get(row.entry.name)
                  : undefined
              const selected = selection.keys.has(row.key)
              return (
                <GitRowMenu
                  label={rowRef(row)}
                  actions={menu(row, selected ? chosen : [row], pull)}
                  onOpenChange={(open) => {
                    if (open && !selected) select({ keys: new Set([row.key]), anchor: row.key })
                  }}
                >
                  <div className={styles.line} data-selected={selected}>
                    <Row
                      aria-pressed={selected}
                      aria-label={
                        row.kind === 'worktree'
                          ? [row.entry.path, row.entry.branch ?? row.entry.head].join(' ')
                          : [
                              (row.entry.remote ? row.entry.remote + '/' : '') + row.entry.name,
                              row.entry.lastCommitSubject,
                            ].join(' ')
                      }
                      onClick={(event) => select(selectGitRow(selection, keys, row.key, event))}
                    />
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
                        <span style={{ width: widths.pull_request }}>
                          {pull && (
                            <Tooltip.Root>
                              <Tooltip.Trigger
                                render={
                                  <PullLink
                                    aria-label={
                                      t('projects.open_pull_request') +
                                      ' #' +
                                      pull.number +
                                      ' ' +
                                      pull.title
                                    }
                                    onClick={() => NSWorkspace.shared.open(pull.url)}
                                  />
                                }
                              >
                                <span className={pullColors[requestClass(pull)]}>#{pull.number}</span>
                              </Tooltip.Trigger>
                              <Tooltip.Popup
                                className={rowStyles.pullTooltip}
                                side="bottom"
                                sideOffset={6}
                              >
                                {t('projects.open_pull_request')}
                              </Tooltip.Popup>
                            </Tooltip.Root>
                          )}
                        </span>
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
                  </div>
                </GitRowMenu>
              )
            }}
          />
        </>
      )}
      {failure && <div role="alert">{failure}</div>}
      {copyError && <span role="alert">Could not copy to clipboard.</span>}
      {!!chosen.length && (
        <div className={styles.bulk}>
          <span>{desktopText(locale, 'projects.selected_count', { count: chosen.length })}</span>
          <BulkAction onClick={clear}>{t('projects.clear_selection')}</BulkAction>
          <BulkAction data-danger="true" disabled={busy || !bulk} onClick={() => ask(bulk)}>
            {commandIcons.trash(11)}
            {cleanupLabel(locale, worktrees, bulk?.entries.length ?? chosen.length)}
          </BulkAction>
        </div>
      )}
      {confirm && confirm.client === client && client.connected && (
        <GitCleanupDialog
          plan={confirm.plan}
          cancel={() => setConfirm(undefined)}
          confirm={() => {
            setConfirm(undefined)
            void perform(confirm.plan)
          }}
        />
      )}
    </div>
  )
}
