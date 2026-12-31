import { bossRequest, type AgentHistorySearchHit, type WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export function employeeResult(hit: AgentHistorySearchHit, locale: DesktopLocale) {
  const detail = [
    hit.person !== hit.title && hit.person,
    hit.project,
    hit.archived && desktopText(locale, 'session.archived'),
    hit.employeeExpired && desktopText(locale, 'boss.status_expired'),
  ]
    .filter(Boolean)
    .join(' · ')
  return {
    id: 'employee:' + hit.taskId + ':' + hit.messageId,
    label: hit.title,
    detail,
    employee: hit,
    rank: 0,
    recency: hit.updatedAt,
  }
}

export function scheduleEmployeeSearch(
  client: WakuClient,
  query: string,
  days: number,
  locale: DesktopLocale,
  publish: (hits: AgentHistorySearchHit[], error?: string) => void,
) {
  let active = true
  const timer = setTimeout(async () => {
    if (!client.connected) return publish([], desktopText(locale, 'boss.unreachable'))
    try {
      const reply = await bossRequest(client, {
        type: 'historySearch',
        query: query.trim(),
        project: null,
        person: null,
        after: String(Math.max(0, Math.floor(Date.now() / 1000) - days * 86400)),
        before: null,
        kind: 'employee',
        limit: 20,
        offset: 0,
      })
      if (!active) return
      if (reply.type === 'historySearch') publish(reply.result.hits)
      else publish([], desktopText(locale, 'boss.unexpected_response'))
    } catch (error) {
      if (active) publish([], error instanceof Error ? error.message : String(error))
    }
  }, 90)
  return () => {
    active = false
    clearTimeout(timer)
  }
}
