import type { AgentSession, Project } from '@waku/client'
import { sidebarTaskDormant } from './sidebar-tasks'
import { hasUnseenReply } from './unseen-replies'

type Preferences = {
  starredIdleBeforeUnseen: boolean
  preferStarredWhenNothingUnread: boolean
  dormantAfterDays: number | null
}

/** Cycle the currently visible task rows using the desktop's attention tiers. */
export function createAttentionNavigation() {
  const visited = new Set<string>()
  let lastPress = 0
  const parked = new Set<string>()
  let landing: string | null = null
  let current: string | null = null
  let reply = 0
  let busy = false
  let preserveUnread = false

  // Capture arrival before the delayed read receipt clears the sidebar dot.
  function observe(task: AgentSession | null, unread: boolean) {
    const id = task?.id ?? null
    const latest = task?.last_reply_at ?? 0
    const running = !!task && !['idle', 'failed'].includes(task.status)
    if (current !== id) {
      if (id !== landing || !id) parked.clear()
      landing = null
      current = id
      preserveUnread = unread
    } else if (latest > reply || (busy && !running)) {
      preserveUnread = true
      if (id) visited.delete(id)
    }
    reply = latest
    busy = running
  }

  function reset() {
    visited.clear()
    parked.clear()
    landing = null
  }

  function next(
    tasks: readonly AgentSession[],
    projects: readonly Project[],
    watermarks: Readonly<Record<string, number>>,
    selected: string | null,
    preferences: Preferences,
    mode: 'next' | 'preview' | 'park' = 'next',
  ): string | null {
    const now = Date.now()
    if (mode === 'next') {
      if (now - lastPress >= 600_000) visited.clear()
      lastPress = now
      if (selected) visited.add(selected)
    }
    const starred = new Set(
      projects.filter((project) => project.starred).map((project) => project.id),
    )
    const tiers: Array<[boolean, boolean | null]> = preferences.starredIdleBeforeUnseen
      ? [
          [true, true],
          [false, true],
          [true, false],
          [false, false],
        ]
      : preferences.preferStarredWhenNothingUnread
        ? [
            [true, true],
            [true, false],
            [false, true],
            [false, false],
          ]
        : [
            [true, true],
            [true, false],
            [false, null],
          ]
    function find(excluded: ReadonlySet<string>): string | null {
      for (const [attention, star] of tiers) {
        const index = tasks.findIndex((task) => task.id === selected)
        const ordered =
          !attention &&
          index >= 0 &&
          !['connecting', 'working', 'waiting', 'background'].includes(tasks[index]!.status)
            ? [...tasks.slice(index + 1), ...tasks.slice(0, index + 1)]
            : tasks
        const match = ordered.find((task) => {
          if (
            task.id === selected ||
            excluded.has(task.id) ||
            task.archived_at ||
            sidebarTaskDormant(task, Math.floor(now / 1000), preferences.dormantAfterDays) ||
            (star !== null && starred.has(task.project_id) !== star)
          )
            return false
          if (!attention)
            return !['connecting', 'working', 'waiting', 'background'].includes(task.status)
          return (
            !task.queued_messages?.length &&
            (task.status === 'waiting' ||
              (hasUnseenReply(task, watermarks) && task.thread_goal?.status !== 'active'))
          )
        })
        if (match) return match.id
      }
      return null
    }
    if (mode === 'preview') return find(new Set())
    if (mode === 'park') {
      if (selected) parked.add(selected)
      landing = find(parked)
      return landing
    }
    parked.clear()
    landing = null
    let target = find(visited)
    if (!target && visited.size) {
      visited.clear()
      target = find(visited)
    }
    if (target) visited.add(target)
    return target
  }
  return {
    next,
    observe,
    reset,
    shouldMarkOnDeparture: (id: string) => id === current && !busy && preserveUnread,
    forget: (id: string) => visited.delete(id),
  }
}
