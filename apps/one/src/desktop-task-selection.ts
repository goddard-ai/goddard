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

export type RemoteDesktopSelection = { hostId: string; scope: string; taskId: string }

export function readRemoteDesktopSelection(storage: StorageAccess, scope: string): RemoteDesktopSelection | null {
  const raw = storage.getItem(key(scope))
  if (!raw?.startsWith('{')) return null
  try {
    const saved: Partial<RemoteDesktopSelection> = JSON.parse(raw)
    return typeof saved.hostId === 'string' && saved.hostId &&
      typeof saved.scope === 'string' && /^remote-terminal-v1:[a-f0-9]{64}$/.test(saved.scope) &&
      typeof saved.taskId === 'string' && saved.taskId
      ? { hostId: saved.hostId, scope: saved.scope, taskId: saved.taskId }
      : null
  } catch {
    return null
  }
}

export function writeRemoteDesktopSelection(
  storage: StorageAccess,
  scope: string,
  selection: RemoteDesktopSelection,
) {
  const value = JSON.stringify(selection)
  if (storage.getItem(key(scope)) !== value) storage.setItem(key(scope), value)
}
