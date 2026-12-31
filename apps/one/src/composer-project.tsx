import { useFileShortcutHints } from './desktop-shortcuts.macos'
import type { DraftShortcut } from './draft-project-switcher'
import type { AgentSession, WakuClient } from '@waku/client'
import type { VirtualListHandle } from 'one'
import { AlertDialog, Input, Popover, Tooltip, VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { createContext, useContext, useEffect, useMemo, useRef, useState } from 'react'
import {
  canSwitchProject,
  filterProjects,
  projectOptions,
  starProject,
  switchTaskProject,
  type ProjectSource,
  type ProjectOption,
} from './project-switch'
import type { ProjectDraftStore } from './project-draft'
import { isProjectlessPath } from './projectless'
import { PickerIcon } from './picker-icon'
import common from './composer-workspace.style'
import listStyle from './composer-branch.style'
import styles from './composer-project.style'
import dialog from './archive-dialog.style'

export const ProjectMenuContext = createContext<{
  shortcut: { current: DraftShortcut | null }
  sources: () => ProjectSource[]
  add: () => void
  openDraft: (
    task: AgentSession,
    store: ProjectDraftStore,
    option: ProjectOption | null,
    current: () => boolean,
  ) => Promise<void>
  moved: (task: AgentSession, option: ProjectOption) => void
} | null>(null)

const Row = createButton(() => common.row)
const Star = createButton(() => styles.star)

export function ComposerProject({
  client,
  task,
  store,
  draft,
  greeting = false,
  blocked,
  label,
  disableTemporary,
  current,
  restoreFocus,
  onError,
}: {
  client: WakuClient
  task: AgentSession
  store: ProjectDraftStore
  draft: boolean
  greeting?: boolean
  blocked: boolean
  label: string
  disableTemporary?: () => void
  current: () => boolean
  restoreFocus: () => void
  onError: (message: string | null) => void
}) {
  const menu = useContext(ProjectMenuContext)
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [index, setIndex] = useState(-1)
  const [pending, setPending] = useState(false)
  const fileHints = useFileShortcutHints()
  const [confirm, setConfirm] = useState<ProjectOption | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const busy = useRef(false)
  const sources = useMemo(() => menu?.sources() ?? [], [menu])
  const options = useMemo(
    () => (open ? projectOptions(sources, client, task.project_id, draft) : []),
    [open, sources, client, task.project_id, draft],
  )
  const rows = useMemo(() => filterProjects(options, query), [options, query])
  const count = rows.length + 1 + Number(draft)
  const active = index < count ? index : -1
  const owner = sources.find((source) => source.client === client)
  const projectless =
    open &&
    !!owner?.projects.some(
      (project) =>
        project.id === task.project_id && isProjectlessPath(project.path, owner.projectlessRoot),
    )
  const locked =
    blocked ||
    !canSwitchProject(task) ||
    (!draft &&
      !owner?.projects.some(
        (project) =>
          project.id !== task.project_id &&
          !project.temporary &&
          project.kind !== 'friends' &&
          !isProjectlessPath(project.path, owner.projectlessRoot),
      ))
  useEffect(() => {
    if (locked) {
      setOpen(false)
      setConfirm(null)
      return
    }
    if (!open) {
      setQuery('')
      setIndex(-1)
      return
    }
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => cancelAnimationFrame(frame)
  }, [open, locked])
  useEffect(() => {
    if (greeting || !menu || !draft || locked || pending || open) return
    const binding: DraftShortcut = {
      client,
      projectId: task.project_id,
      current: () => current() && !busy.current,
      restore: restoreFocus,
      choose: (row) => {
        if (row && selected(row)) return
        run(() => menu.openDraft(task, store, row, current))
      },
    }
    menu.shortcut.current = binding
    return () => {
      if (menu.shortcut.current === binding) menu.shortcut.current = null
    }
  })
  if (!menu) return null
  const host = owner?.host
  const selected = (row: ProjectOption) =>
    row.source.client === client && row.project.id === task.project_id
  function run(action: () => Promise<void>) {
    if (busy.current || blocked || !current()) return
    busy.current = true
    setPending(true)
    onError(null)
    void action()
      .catch((cause) => {
        if (current()) {
          setOpen(false)
          onError(cause instanceof Error ? cause.message : 'Could not switch projects.')
        }
      })
      .finally(() => {
        busy.current = false
        setPending(false)
      })
  }
  function pick(row: ProjectOption | null, confirmed = false) {
    setOpen(false)
    setConfirm(null)
    if (!row && projectless) {
      if (task.incognito) disableTemporary?.()
      return
    }
    if (row && selected(row)) return
    run(async () => {
      if (draft) return menu!.openDraft(task, store, row, current)
      if (!row) return
      const result = await switchTaskProject(client, task, row, confirmed, current)
      if (!current()) return
      if (result === 'confirm') setConfirm(row)
      else menu!.moved(task, row)
    })
  }
  function search(value: string) {
    setQuery(value)
    setIndex(-1)
    if (rows.length) list.current?.scrollToIndex({ index: 0, animated: false, viewPosition: 0 })
  }
  return (
    <>
      <Popover.Root
        open={open}
        onOpenChange={(visible, details) => {
          if (!visible && query && details.reason === 'escape-key') {
            details.cancel()
            search('')
            return
          }
          setOpen(visible)
        }}
        onOpenChangeComplete={(visible) => {
          if (!visible && !confirm && !blocked) restoreFocus()
        }}
      >
        <Tooltip.Root>
          <Tooltip.Trigger
            render={
              <Popover.Trigger
                className={greeting ? styles.greeting : common.chip}
                data-project="true"
                disabled={locked || (pending && !open)}
                aria-label={'Choose a project: ' + label}
              />
            }
          >
            {greeting ? (
              label
            ) : (
              <>
                <PickerIcon icon={host ? 'server' : 'folder'} />
                <span className={common.label}>{label}</span>
              </>
            )}
          </Tooltip.Trigger>
          <Tooltip.Popup className={common.tooltip}>
            {draft && fileHints.newTask ? 'Choose a project (' + fileHints.newTask + ')' : 'Choose a project'}
          </Tooltip.Popup>
        </Tooltip.Root>
        {open && (
          <Popover.Popup
            className={styles.panel}
            side={greeting ? 'bottom' : 'top'}
            align="start"
            sideOffset={6}
            aria-label="Projects"
          >
            <div className={common.header}>
              <div className={common.field}>
                <PickerIcon icon="search" />
                <Input
                  ref={input}
                  value={query}
                  className={common.input}
                  onValueChange={search}
                  aria-label="Search projects"
                  placeholder="Search projects"
                  onKeyDown={(event) => {
                    if (event.isComposing) return
                    if (event.key === 'Escape' && query) {
                      event.preventDefault()
                      event.stopPropagation()
                      search('')
                    }

                    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                      event.preventDefault()
                      const next =
                        event.key === 'ArrowUp'
                          ? active <= 0
                            ? count - 1
                            : active - 1
                          : (active + 1) % count
                      setIndex(next)
                      if (next < rows.length)
                        list.current?.scrollToIndex({
                          index: next,
                          animated: false,
                          viewPosition: 0.5,
                        })
                    }
                    if (event.key === 'Enter') {
                      event.preventDefault()
                      if (event.repeat) return
                      const target = Math.max(0, active)
                      if (target === rows.length) {
                        setOpen(false)
                        menu.add()
                      } else pick(rows[target] ?? null)
                    }
                  }}
                />
              </div>
            </div>
            <div className={listStyle.heading}>Projects</div>
            {rows.length ? (
              <div
                className={listStyle.list}
                style={{ height: Math.min(260, rows.length * 26) + 'px' }}
              >
                <VirtualList
                  ref={list}
                  items={rows}
                  itemKey={(row) => row.key}
                  estimatedRowHeight={26}
                  style={{ flex: 1, minHeight: 0 }}
                  renderItem={(row) => (
                    <div className={styles.item} data-active={rows[active]?.key === row.key}>
                      <Row
                        type="button"
                        data-branch="true"
                        aria-current={selected(row)}
                        onClick={() => pick(row)}
                      >
                        <PickerIcon icon={row.source.host ? 'server' : 'folder'} />
                        <span className={styles.name}>{row.label}</span>
                        {row.source.host && (
                          <span className={styles.hint}>{row.source.host.name}</span>
                        )}
                        {selected(row) && <PickerIcon icon="check" />}
                      </Row>
                      <Star
                        type="button"
                        aria-label={(row.project.starred ? 'Unstar ' : 'Star ') + row.label}
                        aria-pressed={!!row.project.starred}
                        onClick={() =>
                          run(async () => {
                            await starProject(row)
                          })
                        }
                      >
                        <PickerIcon icon="star" />
                      </Star>
                    </div>
                  )}
                />
              </div>
            ) : (
              <div className={listStyle.empty}>No projects found</div>
            )}
            <div className={listStyle.divider} />
            <div className={listStyle.list}>
              <Row
                type="button"
                data-active={active === rows.length}
                onClick={() => {
                  setOpen(false)
                  menu.add()
                }}
              >
                <PickerIcon icon="folder-new" />
                <span className={styles.name}>New project…</span>
                {fileHints.newProject && <span className={styles.hint}>{fileHints.newProject}</span>}
              </Row>
              {draft && (
                <Row
                  type="button"
                  data-active={active === rows.length + 1}
                  onClick={() => pick(null)}
                >
                  <PickerIcon icon="close" />
                  <span className={styles.name}>Don't work in a project</span>
                  {projectless && <PickerIcon icon="check" />}
                </Row>
              )}
            </div>
          </Popover.Popup>
        )}
      </Popover.Root>
      {confirm && (
        <AlertDialog.Root
          open
          onOpenChange={(visible) => {
            if (!visible) {
              setConfirm(null)
              restoreFocus()
            }
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Move this task to {confirm.label}?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  The agent will be told its working directory changed to a different repository.
                  Anything it was doing in the old checkout keeps running there.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  autoFocus
                  className={dialog.row}
                  onClick={() => {
                    setConfirm(null)
                    restoreFocus()
                  }}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className={dialog.row}
                  onClick={() => {
                    pick(confirm, true)
                    restoreFocus()
                  }}
                >
                  Move task
                </button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
