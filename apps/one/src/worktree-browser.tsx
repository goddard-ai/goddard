import type { AgentSession, RepoWorktree } from '@waku/client'
import { useContext, useEffect, useMemo, useRef, useState } from 'react'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { paletteKey } from './palette-navigation'
import type { SyncProject } from './palette-sync'
import {
  checkedSearchWorkspace,
  initialWorktreePages,
  worktreeChoices,
  type SearchChoice,
  type SearchTarget,
  type SearchWorkspace,
  type WorktreePage,
} from './worktree-search'
import { existingWorktreeName, listExistingWorktrees } from './workspace-picker'
import { PickerIcon } from './picker-icon'
import { GitActionIcon } from './git-action-icon'
import styles from './command-palette.style'
import layout from './worktree-browser.style'

export type WorktreeNavigation = {
  target: SearchTarget
  reveal: (projectId: string) => void
  start: (project: SyncProject, workspace: SearchWorkspace) => void
}
const Row = createButton(() => styles.row)

export function WorktreeBrowser({
  projects,
  home,
  tasks,
  navigation,
  focused,
  back,
  close,
  open,
}: {
  projects: SyncProject[]
  home: string | null
  tasks: AgentSession[]
  navigation: WorktreeNavigation
  focused: string | null
  back: () => void
  close: () => void
  open: (task: AgentSession) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [pages, setPages] = useState(() =>
    initialWorktreePages(projects, navigation.target, tasks, focused),
  )
  const page = pages[pages.length - 1]!
  const { project, entry, query } = page
  const [loaded, setLoaded] = useState<{
    project: SyncProject
    entries: RepoWorktree[]
    error?: string
  }>()
  const [failure, setFailure] = useState('')
  const [busy, setBusy] = useState(false)
  const visit = useRef(0)
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const update = (patch: Partial<WorktreePage>) =>
    setPages((previous) => [...previous.slice(0, -1), { ...previous.at(-1)!, ...patch }])
  useEffect(() => {
    let live = true
    if (project && project.current()) {
      void listExistingWorktrees(project.client, project.cwd)
        .then((entries) => {
          if (live) setLoaded({ project, entries })
        })
        .catch((cause) => {
          if (live)
            setLoaded({
              project,
              entries: [],
              error: cause instanceof Error ? cause.message : 'Could not load worktrees.',
            })
        })
    } else setLoaded(undefined)
    return () => {
      live = false
    }
  }, [project])
  useEffect(() => {
    input.current?.focus()
    return () => {
      visit.current++
    }
  }, [project, entry])
  const list = project === loaded?.project ? loaded : undefined
  const current =
    project?.remote?.hostId === navigation.target.hostId ? navigation.target.cwd : null
  const error =
    failure ||
    (project && !project.current()
      ? desktopText(locale, 'errors.daemon_disconnected')
      : list?.error)
  const { archived } = page
  const choices = useMemo(
    () =>
      worktreeChoices(
        { project, entry, query, archived },
        projects,
        list?.entries ?? [],
        tasks,
        current,
        home,
        locale,
        Date.now(),
      ),
    [project, entry, query, archived, projects, list, tasks, current, home, locale],
  )
  const found = choices.findIndex((choice) => choice.id === page.cursor)
  const index =
    found >= 0
      ? found
      : Math.max(
          0,
          choices.findIndex((row) => row.kind === 'task'),
        )
  const selected = choices[index]
  useEffect(() => {
    buttons.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, selected?.id])
  const placeholder = project
    ? [
        project.name,
        entry && existingWorktreeName(entry.path),
        desktopText(
          locale,
          entry
            ? 'command_palette.worktree_task_placeholder'
            : 'command_palette.run_script_worktree_placeholder',
        ),
      ]
        .filter(Boolean)
        .join(' · ')
    : desktopText(locale, 'command_palette.run_script_project_placeholder')
  function previous() {
    visit.current++
    setBusy(false)
    setFailure('')
    if (pages.length === 1) back()
    else setPages(pages.slice(0, -1))
  }
  async function activate(row: SearchChoice) {
    if (busy) return
    setFailure('')
    if (row.kind === 'back') return previous()
    if (row.kind === 'archive') return update({ archived: !page.archived, cursor: row.id })
    if (row.kind === 'project' || row.kind === 'checkout') {
      const next =
        row.kind === 'project'
          ? { project: row.project, query: '' }
          : { project, entry: row.entry, query: '' }
      setPages([...pages.slice(0, -1), { ...page, cursor: row.id }, next])
      return
    }
    if (!project || !entry || !project.current())
      return setFailure(desktopText(locale, 'errors.daemon_disconnected'))
    if (row.kind === 'task') {
      navigation.reveal(project.projectId)
      open(row.task)
      close()
      return
    }
    const token = ++visit.current
    setBusy(true)
    try {
      const workspace = await checkedSearchWorkspace(project, entry)
      if (token !== visit.current) return
      navigation.start(project, workspace)
      navigation.reveal(project.projectId)
      close()
    } catch (cause) {
      if (token === visit.current)
        setFailure(cause instanceof Error ? cause.message : 'Could not open the worktree.')
    } finally {
      if (token === visit.current) setBusy(false)
    }
  }
  return (
    <div
      className={styles.overlay}
      onClick={() => {
        visit.current++
        close()
      }}
    >
      <section
        className={styles.dialog}
        role="dialog"
        aria-modal="true"
        aria-label={desktopText(locale, 'command_palette.search_worktrees')}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          const action = paletteKey(
            event,
            event.nativeEvent.isComposing,
            Infinity,
            index,
            choices.length,
          )
          if (action === null) return
          event.preventDefault()
          event.stopPropagation()
          if (action === 'dismiss') previous()
          else if (typeof action === 'number') update({ cursor: choices[action]?.id })
          else if (action === 'confirm' && selected && !event.repeat) void activate(selected)
        }}
      >
        <Input
          ref={input}
          autoFocus
          className={styles.input}
          aria-label={placeholder}
          placeholder={placeholder}
          value={query}
          onValueChange={(query) => update({ query, cursor: undefined })}
          aria-controls="worktree-results"
          aria-activedescendant={selected ? 'worktree-result-' + index : undefined}
        />
        <div id="worktree-results" role="listbox" className={styles.list} aria-busy={busy}>
          {error ? (
            <div role="alert" className={styles.empty}>
              {error}
            </div>
          ) : project && !list ? (
            <div role="status" className={styles.empty}>
              {desktopText(locale, 'command_palette.loading_worktrees')}
            </div>
          ) : !choices.length ? (
            <div className={styles.empty}>{desktopText(locale, 'command_palette.no_projects')}</div>
          ) : null}
          {choices.map((choice, i) => (
            <Row
              type="button"
              role="option"
              tabIndex={-1}
              id={'worktree-result-' + i}
              key={choice.id}
              aria-selected={i === index}
              ref={(button) => {
                buttons.current[i] = button
              }}
              onMouseEnter={() => update({ cursor: choice.id })}
              onClick={() => void activate(choice)}
            >
              <span className={layout.line}>
                {choice.kind === 'archive' ? (
                  <GitActionIcon name="archive" size={14} />
                ) : choice.kind === 'task' ? (
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
                  </svg>
                ) : (
                  <PickerIcon icon={choice.kind === 'create' ? 'plus' : 'folder'} size={14} />
                )}
                <span className={layout.name}>{choice.label}</span>
                {choice.detail && <span className={styles.detail}>{choice.detail}</span>}
              </span>
            </Row>
          ))}
        </div>
      </section>
    </div>
  )
}
