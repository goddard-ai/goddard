import type { AgentSession } from '@waku/client'
import type { TaskAction } from './task-navigation-shortcuts'

/** A batch can outlive its last visible row. Never redirect it to the open task. */
export function taskShortcutTarget(
  action: TaskAction,
  batchSize: number,
  batch: readonly AgentSession[],
  viewed: AgentSession | null,
  remote: boolean,
  terminalFocused: boolean,
) {
  if (action === 'latest-unseen') return 'next'
  if (action === 'park') return batchSize ? null : 'park'
  if (action === 'pin' && terminalFocused) return null
  if (batchSize) return batch.length === batchSize ? batch : null
  if (remote) return 'remote'
  return viewed ? [viewed] : null
}
