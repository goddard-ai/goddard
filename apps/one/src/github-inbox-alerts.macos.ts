import { One } from 'one'
import { createGithubInboxDelivery } from './github-inbox-delivery'

export function createMacGithubInboxDelivery(daemonIdentity: string) {
  return createGithubInboxDelivery(One.Notifications, daemonIdentity)
}
