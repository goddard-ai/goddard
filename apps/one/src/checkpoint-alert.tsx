import { useSnapshot } from 'onyxia/valtio'
import type { createCheckpointCoordinator } from './checkpoint-coordinator'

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
