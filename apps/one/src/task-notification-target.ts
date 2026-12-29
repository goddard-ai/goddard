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
