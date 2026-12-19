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
