import type { WakuClient } from '@waku/client'

type PromptWarning =
  | { key: 'session.worktree_lfs_skipped' }
  | { key: 'errors.capture_pre_turn_checkpoint' | 'errors.capture_turn_checkpoint'; error: string }

type Listener = (taskId: string, warning: PromptWarning) => void
const listeners = new WeakMap<WakuClient, Set<Listener>>()

export function watchPromptWarnings(client: WakuClient, listener: Listener) {
  const group = listeners.get(client) ?? new Set<Listener>()
  listeners.set(client, group)
  group.add(listener)
  return () => {
    group.delete(listener)
  }
}

export function reportPromptWarning(client: WakuClient, taskId: string, warning: PromptWarning) {
  listeners.get(client)?.forEach((listener) => listener(taskId, warning))
}
