import type { createTerminalCloseQueue } from './terminal-close-queue'

export function finishRemoteTerminalClose(
  id: string,
  closed: boolean,
  queue: ReturnType<typeof createTerminalCloseQueue>,
  save: () => void,
) {
  try {
    save()
    if (closed) queue.confirm(id)
    else queue.release(id)
    return true
  } catch {
    // The close intent must survive until the old layout has been replaced.
    return false
  }
}

export function activateRemoteCloseRecovery(save: () => void, connect: () => void) {
  // A fast close acknowledgement may remove the intent immediately.
  // Replace the old layout before permitting that acknowledgement.
  save()
  connect()
}
