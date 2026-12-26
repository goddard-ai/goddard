import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useCallback, useSyncExternalStore } from 'react'
import type { QueuedMessage } from '@waku/client'
import type { createCheckpointCoordinator } from './checkpoint-coordinator'

export function useTranscriptCheckpoint(
  checkpoints: ReturnType<typeof createCheckpointCoordinator> | null | undefined,
  taskId: string | null,
  queue: readonly QueuedMessage[] | undefined,
) {
  const observe = useCallback((change: () => void) =>
    checkpoints ? subscribe(checkpoints.state, change) : () => {}, [checkpoints])
  const turn = useSyncExternalStore(observe, () =>
    taskId ? checkpoints?.state.capturing[taskId] : undefined)
  const captured = useSyncExternalStore(observe, () =>
    taskId ? checkpoints?.state.captured[taskId] : undefined)
  return {
    pendingTurn: queue?.some((message) => !message.source || message.source === 'user') ? turn : undefined,
    captured,
  }
}

export function CheckpointAlert({
  checkpoints,
  taskId,
  queueError,
  label = 'Retry checkpoint',
}: {
  checkpoints: ReturnType<typeof createCheckpointCoordinator>
  taskId: string
  queueError?: string
  label?: string
}) {
  const error = useSnapshot(checkpoints.state).errors[taskId]
  if (!error || error === queueError) return null
  return (
    <div className="error-message" role="alert">
      <div>{error}</div>
      <button type="button" className="retry-button" onClick={() => checkpoints.retry(taskId)}>
        {label}
      </button>
    </div>
  )
}
