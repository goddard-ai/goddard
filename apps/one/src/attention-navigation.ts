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
  function next(
    tasks: readonly AgentSession[],
    projects: readonly Project[],
    watermarks: Readonly<Record<string, number>>,
    selected: string | null,
    preferences: Preferences,
    preview = false,
  ): string | null {
    const now = Date.now()
    if (!preview) {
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
    if (preview) return find(new Set())
    let target = find(visited)
    if (!target && visited.size) {
      visited.clear()
      target = find(visited)
    }
    if (target) visited.add(target)
    return target
  }
  return { next, reset: () => visited.clear(), forget: (id: string) => visited.delete(id) }
}
