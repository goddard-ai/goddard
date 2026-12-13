import type { AgentSession, Project } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { Input } from 'one/ui'
import { useMemo, useState } from 'react'
import { sidebarTaskTimestamp, sidebarTaskVisible } from './sidebar-tasks'
import styles from './command-palette.style'

type Entry = {
  id: string
  label: string
  detail?: string
  rank: number
  recency: number
  run: () => void
}

/** The task and project commands of the desktop command palette. */
export function CommandPalette({
  tasks,
  projects,
  focusedProject,
  onClose,
  onSelectTask,
  onFocusProject,
  onNewTask,
}: {
  tasks: readonly AgentSession[]
  projects: readonly Project[]
  focusedProject: string | null
  onClose: () => void
  onSelectTask: (id: string) => void
  onFocusProject: (id: string | null) => void
  onNewTask: () => void
}) {
  const [query, setQuery] = useState('')
  const [mode, setMode] = useState<'main' | 'focus'>('main')
  const [selected, setSelected] = useState(0)
  const results = useMemo(() => {
    const entries: Entry[] = []
    const add = (
      id: string,
      label: string,
      detail: string | undefined,
      recency: number,
      run: () => void,
    ) => {
      const rank = fuzzyScore(query, label)
      if (rank != null) entries.push({ id, label, detail, rank, recency, run })
    }
    if (mode === 'focus') {
      for (const project of projects)
        add(project.id, project.name, project.path, 0, () => {
          onFocusProject(project.id)
          onClose()
        })
    } else {
      add('new-task', 'New task', undefined, 0, () => {
        onClose()
        onNewTask()
      })
      add('focus-project', 'Focus project…', undefined, 0, () => {
        setMode('focus')
        setQuery('')
        setSelected(0)
      })
      if (focusedProject)
        add('unfocus-project', 'Unfocus project', undefined, 0, () => {
          onFocusProject(null)
          onClose()
        })
      for (const task of tasks) {
        if (
          !sidebarTaskVisible(task) ||
          task.boss_managed ||
          (focusedProject && task.project_id !== focusedProject)
        )
          continue
        const title =
          task.title.trim() && task.title !== 'New task'
            ? task.title
            : task.auto_title?.trim() || 'New Task'
        const project = projects.find((candidate) => candidate.id === task.project_id)
        add(`task:${task.id}`, title, project?.name, sidebarTaskTimestamp(task), () => {
          onSelectTask(task.id)
          onClose()
        })
      }
    }
    return entries.sort((a, b) => b.rank - a.rank || b.recency - a.recency).slice(0, 60)
  }, [
    query,
    mode,
    tasks,
    projects,
    focusedProject,
    onClose,
    onSelectTask,
    onFocusProject,
    onNewTask,
  ])
  const index = Math.min(selected, Math.max(0, results.length - 1))
  return (
    <div className={styles.overlay} onClick={onClose}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        className={styles.dialog}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault()
            event.stopPropagation()
            if (mode === 'focus') {
              setMode('main')
              setQuery('')
              setSelected(0)
            } else onClose()
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault()
            if (results.length)
              setSelected(
                (index + (event.key === 'ArrowDown' ? 1 : results.length - 1)) % results.length,
              )
          } else if (event.key === 'Enter') {
            event.preventDefault()
            results[index]?.run()
          }
        }}
      >
        <Input
          autoFocus
          className={styles.input}
          aria-label={
            mode === 'focus' ? 'Select a project to focus' : 'Search tasks or run a command'
          }
          placeholder={
            mode === 'focus' ? 'Select a project to focus…' : 'Search tasks or run a command…'
          }
          value={query}
          onValueChange={(value) => {
            setQuery(value)
            setSelected(0)
          }}
        />
        <div role="listbox" aria-label="Search results" className={styles.list}>
          {results.map((entry, position) => (
            <button
              type="button"
              role="option"
              aria-selected={index === position}
              className={styles.row}
              key={entry.id}
              onMouseEnter={() => setSelected(position)}
              onClick={entry.run}
            >
              <span>{entry.label}</span>
              {entry.detail && <span className={styles.detail}>{entry.detail}</span>}
            </button>
          ))}
          {!results.length && <div className={styles.empty}>No matching tasks or commands</div>}
        </div>
      </section>
    </div>
  )
}
