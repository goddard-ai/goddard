import type { AgentSession } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { proxy, ref, useSnapshot } from 'onyxia/valtio'
import { useEffect, useMemo, useRef, useState } from 'react'
import { taskTitle } from './task-row'
import { TaskStatus, taskStatusLabel } from './task-status'
import {
  confirmTask,
  moveTaskCursor,
  recentTasks,
  saveRecentTasks,
  taskCursor,
  type TaskCursor,
} from './task-switch'
import shared from './finder-project-switcher.style'
import styles from './task-switcher.style'

const Row = createButton(() => shared.row)
type Visit = TaskCursor & { scope: string; previous: HTMLElement | null; location: string }
type Props = {
  scope: string | null
  location: string
  current: string | null
  tasks: readonly AgentSession[]
  legacy?: () => unknown
  blocked: boolean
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
  dormant,
  project,
  unread,
  open,
  select,
  error,
}: Props) {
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
    cursor.previous?.focus()
    if (id) select(id)
  }

  useEffect(() => {
    if (blocked) active.visit = null
    // A quick Control release can arrive before the first overlay render.
    function down(raw: Event) {
      const e = raw as KeyboardEvent
      if (!scope || blocked || e.defaultPrevented || e.isComposing) return
      const cursor = active.visit
      const chord = e.ctrlKey && !e.altKey && !e.metaKey && e.key === 'Tab'
      if (!chord && !cursor) return
      e.preventDefault()
      e.stopPropagation()
      if (!cursor) {
        const initial = taskCursor(tasks, dormant, history.current, current, e.shiftKey)
        if (!initial) return
        const previous = document.activeElement as HTMLElement | null
        open(initial.ids)
        active.visit = ref({ ...initial, scope, location, previous })
      } else if (e.key === 'Escape') finish(false)
      else if (e.key === 'Enter') finish(true)
      else if (
        chord ||
        ['Home', 'End', 'ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp'].includes(e.key)
      )
        active.visit = ref({ ...cursor, ...moveTaskCursor(cursor, e.key, e.shiftKey) })
    }
    function up(raw: Event) {
      if (active.visit && !(raw as KeyboardEvent).ctrlKey) finish(true)
    }
    function blur() {
      active.visit = null
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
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
                  if (active.visit && active.visit.index !== index)
                    active.visit = ref({ ...active.visit, index })
                }}
                onClick={() => finish(true, index)}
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
