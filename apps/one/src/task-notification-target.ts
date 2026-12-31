import { notificationId } from './notification-profile'

const taskIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export function remoteTaskNotificationId(scope: string, taskId: string) {
  return `remote-task-${scope}-${taskId}`
}

export function taskNotificationTarget(
  identifier: string,
  data: Record<string, unknown>,
  daemonIdentity: string | null,
) {
  const { taskId, remoteHostId, remoteScope } = data
  if (typeof taskId !== 'string' || !taskIdPattern.test(taskId)) return null
  if (
    daemonIdentity &&
    data.daemonIdentity === daemonIdentity &&
    identifier === notificationId('task', taskId, daemonIdentity)
  )
    return { taskId, identifier }
  if (
    typeof remoteHostId === 'string' && remoteHostId.length > 0 &&
    typeof remoteScope === 'string' && /^remote-terminal-v1:[a-f0-9]{64}$/.test(remoteScope) &&
    identifier === remoteTaskNotificationId(remoteScope, taskId)
  ) return { taskId, identifier, remote: { hostId: remoteHostId, scope: remoteScope } }
  return null
}

type TaskTarget = NonNullable<ReturnType<typeof taskNotificationTarget>>
export type TaskNotificationVisit = TaskTarget & { navigationVersion: number }

// Native responses survive workspace remounts. React can batch several taps
// into one render, so retire superseded responses as soon as they arrive.
export function taskNotificationVisits(acknowledge: (identifier: string) => void) {
  let pending: TaskNotificationVisit | null = null
  return {
    receive(target: TaskTarget, navigationVersion: number) {
      const previous = pending
      const visit = { ...target, navigationVersion }
      pending = visit
      // Acknowledging an identifier removes every native copy, even a newer tap.
      if (previous && previous.identifier !== target.identifier) acknowledge(previous.identifier)
      return visit
    },
    owns(visit: TaskNotificationVisit) {
      return pending === visit
    },
    finish(visit: TaskNotificationVisit) {
      if (pending !== visit) return
      pending = null
      acknowledge(visit.identifier)
    },
  }
}
