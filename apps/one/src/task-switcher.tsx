import type { AgentSession } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { proxy, ref, useSnapshot } from 'onyxia/valtio'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { desktopTaskNavigation } from './desktop-shortcuts.macos'
import {
  taskNavigationMatcher,
  isTaskAction,
  navigationAction,
  releasesTaskSwitch,
  type TaskMovement,
  type NavigationAction,
  type NavigationMode,
} from './task-navigation-shortcuts'
import { taskTitle } from './task-row'
import { TaskStatus, taskStatusLabel } from './task-status'
import {
  confirmTask,
  moveTaskCursor,
  recentTasks,
  reconcileTaskCursor,
  saveRecentTasks,
  taskCursor,
  type TaskCursor,
} from './task-switch'
import shared from './finder-project-switcher.style'
import styles from './task-switcher.style'

const Row = createButton(() => shared.row)
type SwitchAction = TaskMovement | 'confirm' | 'cancel'
export type TerminalTaskSwitch = (action: SwitchAction, pane: string, restore: () => void) => void
type Visit = TaskCursor & { scope: string; restore: () => void; location: string; pane?: string }
type Props = {
  scope: string | null
  location: string
  current: string | null
  tasks: readonly AgentSession[]
  legacy?: () => unknown
  blocked: boolean
  terminalFocused: () => boolean
  terminalSwitch: { current: TerminalTaskSwitch | null }
  mode: Exclude<NavigationMode, 'switcher'>
  navigate: (action: NavigationAction) => boolean
  dormant: (task: AgentSession) => boolean
  project: (task: AgentSession) => string | undefined
  unread: (task: AgentSession) => boolean
  open: (ids: string[]) => void
  select: (id: string) => void
  error: (message: string) => void
}

export function TaskSwitcher({
  scope,
  location,
  current,
  tasks,
  legacy,
  blocked,
  terminalFocused,
  terminalSwitch,
  mode,
  navigate,
  dormant,
  project,
  unread,
  open,
  select,
  error,
}: Props) {
  const keys = useRef<ReturnType<typeof taskNavigationMatcher> | null>(null)
  useEffect(() => {
    keys.current = taskNavigationMatcher(desktopTaskNavigation())
    return () => {
      keys.current = null
    }
  }, [scope, location, blocked, mode])
  const history = useRef<string[]>([])
  const [active] = useState(() => proxy<{ visit: Visit | null }>({ visit: null }))
  const { visit } = useSnapshot(active)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  useEffect(() => {
    history.current = []
    active.visit = null
    if (!scope) return
    try {
      history.current = recentTasks(localStorage, scope, legacy)
    } catch {
      error('Could not read recently viewed tasks.')
    }
  }, [scope, legacy])
  useEffect(() => {
    if (!scope || !current) return
    history.current = [current, ...history.current.filter((id) => id !== current)]
    try {
      saveRecentTasks(localStorage, scope, history.current, tasks)
    } catch {
      error('Could not save recently viewed tasks.')
    }
  }, [scope, current])

  function finish(commit: boolean, pointer?: number) {
    const cursor = active.visit
    if (!cursor) return
    keys.current?.reset()
    active.visit = null
    if (cursor.scope !== scope || blocked) return
    if (pointer === undefined && cursor.location !== location) return
    const id =
      commit &&
      confirmTask(
        pointer === undefined ? cursor : { ...cursor, index: pointer },
        current,
        tasks,
        dormant,
        pointer !== undefined,
      )
    if (!cursor.pane || !id) cursor.restore()
    if (id) select(id)
  }

  useEffect(() => {
    if (blocked) active.visit = null
    function cycle(action: SwitchAction, pane?: string, restore?: () => void) {
      if (!scope || blocked) return
      const cursor = active.visit
      if (pane && cursor && cursor.pane !== pane) return
      if (!cursor) {
        if (action !== 'forward' && action !== 'backward') return
        const initial = taskCursor(tasks, dormant, history.current, current, action === 'backward')
        if (!initial) return
        const previous = document.activeElement as HTMLElement | null
        open(initial.ids)
        active.visit = ref({
          ...initial,
          scope,
          location,
          pane,
          restore: restore ?? (() => previous?.focus()),
        })
      } else if (action === 'cancel') finish(false)
      else if (action === 'confirm') finish(true)
      else active.visit = ref({ ...cursor, ...moveTaskCursor(cursor, action) })
    }
    terminalSwitch.current = (action, pane, restore) => {
      if (
        !active.visit &&
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      )
        return
      cycle(action, pane, restore)
    }
    // A quick Control release can arrive before the first overlay render.
    function down(raw: Event) {
      const e = raw as KeyboardEvent
      if (!scope || blocked) return
      const cursor = active.visit
      const surface = cursor
        ? 'switcher'
        : mode === 'workspace' && terminalFocused()
          ? 'terminal'
          : mode
      const action = keys.current?.match(e, surface)
      if (e.defaultPrevented || e.isComposing || (!action && !cursor)) return
      if (
        !cursor &&
        action &&
        (action === 'prefix' || isTaskAction(action)) &&
        document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]')
      ) {
        keys.current?.reset()
        return
      }
      if (action && navigationAction(action)) {
        if (navigate(action)) {
          e.preventDefault()
          e.stopPropagation()
        }
        return
      }
      e.preventDefault()
      e.stopPropagation()
      if (!action || action === 'prefix') return
      cycle(action)
    }
    function up(raw: Event) {
      const event = raw as KeyboardEvent
      if (active.visit && releasesTaskSwitch(event)) finish(true)
    }
    function blur() {
      keys.current?.reset()
      active.visit = null
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
      terminalSwitch.current = null
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', blur)
    }
  })
  useEffect(() => {
    if (!visit || visit !== active.visit) return
    const row = buttons.current[visit.index]
    row?.focus()
    row?.scrollIntoView({ block: 'nearest' })
  }, [visit])
  const visible = !!visit && visit.scope === scope
  const byId = useMemo(
    () => (visible ? new Map(tasks.map((task) => [task.id, task])) : null),
    [visible, tasks],
  )
  useLayoutEffect(() => {
    if (!visit || !byId || blocked || active.visit !== visit) return
    const next = reconcileTaskCursor(active.visit, byId, dormant)
    if (!next) finish(false)
    else if (next !== active.visit) active.visit = ref({ ...active.visit, ...next })
  }, [visit, byId, dormant, blocked])
  if (!visit || !byId) return null
  return (
    <div className={shared.overlay} onMouseDown={() => finish(false)}>
      <section className={shared.card} onMouseDown={(event) => event.stopPropagation()}>
        <div className={shared.heading}>Recently viewed</div>
        <div className={styles.list} role="listbox" aria-label="Recently viewed">
          {visit.ids.map((id, index) => {
            const task = byId.get(id)
            if (!task) return null
            const name = project(task)
            const title = taskTitle(task.title, task.auto_title)
            const unseen = unread(task)
            return (
              <Row
                key={id}
                type="button"
                role="option"
                aria-selected={visit.index === index}
                aria-label={[title, name, taskStatusLabel(task.status, unseen)]
                  .filter(Boolean)
                  .join(', ')}
                ref={(button) => {
                  buttons.current[index] = button
                }}
                onMouseMove={() => {
                  if (active.visit === visit && active.visit.index !== index)
                    active.visit = ref({ ...active.visit, index })
                }}
                onClick={() => {
                  if (active.visit?.ids[index] === id) finish(true, index)
                }}
              >
                <span className={shared.name}>{title}</span>
                {name && <span className={styles.project}>{name}</span>}
                <span className={styles.status}>
                  {task.status === 'idle' && !unseen ? (
                    <span className={styles.idle} />
                  ) : (
                    <TaskStatus status={task.status} unread={unseen} />
                  )}
                </span>
              </Row>
            )
          })}
        </div>
      </section>
    </div>
  )
}
