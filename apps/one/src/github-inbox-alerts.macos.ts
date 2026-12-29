import type { NotificationProfile } from './notification-profile'
import { One } from 'one'
import { createGithubInboxDelivery } from './github-inbox-delivery'

export function createMacGithubInboxDelivery(profile: NotificationProfile) {
  return createGithubInboxDelivery(One.Notifications, profile)
}
