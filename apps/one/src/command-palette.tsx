import type { AgentSession, Project, SessionMessageMatch, WakuClient } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { parseSessionMessageSearch, resolveNamedSearchProject } from '@waku/client/session-search'
import { Input } from 'one/ui'
import { useEffect, useMemo, useState } from 'react'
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
  allProjects,
  client,
  focusedProject,
  onClose,
  onSelectTask,
  onFocusProject,
  onNewTask,
}: {
  tasks: readonly AgentSession[]
  projects: readonly Project[]
  allProjects: readonly Project[]
  client: WakuClient | null
  focusedProject: string | null
  onClose: () => void
  onSelectTask: (id: string, messageId?: string) => void
  onFocusProject: (id: string | null) => void
  onNewTask: () => void
}) {
  const [query, setQuery] = useState('')
  const [mode, setMode] = useState<'main' | 'focus'>('main')
  const [selected, setSelected] = useState(0)
  const [matches, setMatches] = useState<SessionMessageMatch[]>([])
  const [matchesQuery, setMatchesQuery] = useState('')
  const [searchError, setSearchError] = useState<string | null>(null)
  const [searching, setSearching] = useState(false)
  const parsed = useMemo(() => parseSessionMessageSearch(query), [query])
  const projectIds = new Set(
    parsed.projects
      .map((value) => resolveNamedSearchProject(allProjects, value))
      .filter((id): id is string => id != null),
  )
  const taskAllowed = (task: AgentSession) =>
    sidebarTaskVisible({ ...task, archived_at: null }) &&
    (parsed.scope === 'any' ||
      (parsed.scope === 'archived' ? task.archived_at != null : task.archived_at == null)) &&
    !task.boss_managed &&
    (!focusedProject || task.project_id === focusedProject) &&
    (!parsed.projects.length || projectIds.has(task.project_id)) &&
    (!parsed.statuses.length || parsed.statuses.includes(task.status))
  const searchableIds = tasks
    .filter(taskAllowed)
    .map((task) => task.id)
    .sort()
    .join(',')
  useEffect(() => {
    let active = true
    setMatches([])
    setSearchError(null)
    const text = query.trim()
    if (
      !client ||
      mode !== 'main' ||
      parsed.text.trim().length < 2 ||
      !searchableIds ||
      parsed.limit === 0
    ) {
      setSearching(false)
      return
    }
    setSearching(true)
    const timer = setTimeout(() => {
      void client
        .request({
          type: 'searchSessionMessages',
          query: text,
          limit: Math.min(parsed.limit ?? 40, 200),
          scope: parsed.scope ?? 'active',
          sessionIds: searchableIds.split(','),
        })
        .then((response) => {
          if (!active) return
          if (response.type !== 'sessionMessageMatches')
            throw new Error('Could not search task messages.')
          setMatches(response.matches)
          setMatchesQuery(text)
        })
        .catch((cause) => {
          if (active)
            setSearchError(
              cause instanceof Error ? cause.message : 'Could not search task messages.',
            )
        })
        .finally(() => {
          if (active) setSearching(false)
        })
    }, 90)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [client, query, mode, searchableIds, parsed.text, parsed.limit, parsed.scope])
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
        if (!taskAllowed(task)) continue
        const title =
          task.title.trim() && task.title !== 'New task'
            ? task.title
            : task.auto_title?.trim() || 'New Task'
        const project = projects.find((candidate) => candidate.id === task.project_id)
        const rank = fuzzyScore(parsed.text, title)
        if (rank != null)
          entries.push({
            id: `task:${task.id}`,
            label: title,
            detail: [task.archived_at != null ? 'Archived' : null, project?.name]
              .filter(Boolean)
              .join(' · '),
            rank,
            recency: sidebarTaskTimestamp(task),
            run: () => {
              onSelectTask(task.id)
              onClose()
            },
          })
      }
    }
    if (mode === 'main') {
      for (const match of matchesQuery === query.trim() ? matches : []) {
        const task = tasks.find((candidate) => candidate.id === match.session_id)
        if (!task || !taskAllowed(task)) continue
        const title =
          task.title.trim() && task.title !== 'New task'
            ? task.title
            : task.auto_title?.trim() || 'New Task'
        entries.push({
          id: `message:${match.message_id}`,
          label: title,
          detail: `${task.archived_at != null ? 'Archived · ' : ''}${match.source === 'user' ? 'You' : 'Agent'}: ${match.snippet}`,
          rank: match.relevance ?? 0,
          recency: match.session_updated_at ?? sidebarTaskTimestamp(task),
          run: () => {
            onSelectTask(task.id, match.message_id)
            onClose()
          },
        })
      }
    }
    const sorted = entries.sort((a, b) => b.rank - a.rank || b.recency - a.recency)
    if (mode !== 'main' || parsed.limit == null) return sorted.slice(0, 60)
    let taskCount = 0
    return sorted
      .filter(
        (entry) =>
          (!entry.id.startsWith('task:') && !entry.id.startsWith('message:')) ||
          taskCount++ < parsed.limit!,
      )
      .slice(0, 60)
  }, [
    query,
    mode,
    matches,
    matchesQuery,
    tasks,
    projects,
    allProjects,
    parsed,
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
          {searching && (
            <div className={styles.empty} role="status">
              Searching…
            </div>
          )}
          {searchError && (
            <div className={styles.empty} role="alert">
              {searchError}
            </div>
          )}
          {!results.length && !searching && !searchError && (
            <div className={styles.empty}>No matching tasks or commands</div>
          )}
        </div>
      </section>
    </div>
  )
}
