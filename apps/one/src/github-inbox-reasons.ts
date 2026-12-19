import type { NotificationReason } from '@waku/client'

export const githubNotificationReasons: Record<NotificationReason, string> = {
  assign: 'Assigned',
  author: 'Author',
  ciActivity: 'CI activity',
  comment: 'Comment',
  invitation: 'Invitation',
  manual: 'Manual',
  mention: 'Mentioned',
  reviewRequested: 'Review requested',
  securityAlert: 'Security alert',
  stateChange: 'State change',
  subscribed: 'Subscribed',
  teamMention: 'Team mention',
  other: 'Activity',
}
