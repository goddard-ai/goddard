import type { One } from 'one'
import type { NotificationThread } from '@waku/client'
import { githubNotificationReasons } from './github-inbox-reasons'

/** Ask only when a new eligible inbox event needs a banner. */
export function createGithubInboxDelivery(
  notifications: typeof One.Notifications,
  daemonIdentity: string,
) {
  let permission: Promise<boolean> | undefined
  function ensurePermission() {
    if (permission) return permission
    const pending = (async () => {
      const current = await notifications.getPermissions()
      if (current.granted) return true
      if (current.status !== 'undetermined' || !current.canAskAgain) return false
      return (
        await notifications.requestPermissions({ ios: { allowAlert: true, allowSound: true } })
      ).granted
    })()
    permission = pending
    void pending
      .finally(() => {
        if (permission === pending) permission = undefined
      })
      .catch(() => {})
    return pending
  }
  return async (thread: NotificationThread, current: () => boolean) => {
    if (!current() || !(await ensurePermission()) || !current()) return
    await notifications.schedule({
      identifier: `github-notification-${thread.id}`,
      content: {
        title: thread.title,
        body: `${thread.repo} · ${githubNotificationReasons[thread.reason] ?? 'Activity'}`,
        data: { githubThreadId: thread.id, daemonIdentity },
        sound: true,
      },
      trigger: null,
    })
  }
}
