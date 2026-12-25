import type { AgentSession } from '@waku/client'
import { sidebarTaskVisible } from './sidebar-tasks'

type Task = Parameters<typeof sidebarTaskVisible>[0] & Pick<AgentSession, 'id' | 'incognito' | 'friend_peer_id'>
type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const key = (scope: string) => 'goddard.one.selected-task.v1:' + encodeURIComponent(scope)

export function restorableDesktopTask(tasks: readonly Task[], id: unknown): string | null {
  const task = typeof id === 'string' && tasks.find((item) => item.id === id)
  return task && !task.incognito && !task.friend_peer_id && sidebarTaskVisible(task)
    ? task.id
    : null
}

export function readDesktopTaskSelection(
  storage: StorageAccess,
  scope: string,
  tasks: readonly Task[],
  legacy?: () => unknown,
) {
  const saved = storage.getItem(key(scope))
  if (saved !== null) return restorableDesktopTask(tasks, saved)
  const state = legacy?.()
  if (!state || typeof state !== 'object' || !('app_state_version' in state) ||
      state.app_state_version !== 1 || !('selected_session' in state)) return null
  return restorableDesktopTask(tasks, state.selected_session)
}

export function writeDesktopTaskSelection(storage: StorageAccess, scope: string, taskId: string | null) {
  const stored = taskId ?? ''
  if (storage.getItem(key(scope)) !== stored) storage.setItem(key(scope), stored)
}
