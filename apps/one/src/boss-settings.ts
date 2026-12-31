import { bossRequest, type BossIdentity, type WakuClient } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

type Style = BossIdentity['avatarStyle']
const styles = {
  gaze: 'boss.avatar_style_gaze',
  diceBear: 'boss.avatar_style_dicebear',
  lineFace: 'boss.avatar_style_line_face',
  agentAvatars: 'boss.avatar_style_agent',
  avvvatars: 'boss.avatar_style_avvvatars',
  mascots: 'boss.avatar_style_mascots',
} as const satisfies Record<Style, string>
const days = [1, 3, 7, 14, 30, 0]

export function bossOptions(locale: DesktopLocale) {
  return {
    style: (Object.keys(styles) as Style[]).map((value) => ({
      value,
      label: desktopText(locale, styles[value]),
    })),
    days: days.map((count) => ({
      value: String(count),
      label: desktopText(
        locale,
        count === 0
          ? 'experiments.employee_search_off'
          : count === 1
            ? 'settings.dormant_after_one_day'
            : 'settings.dormant_after_days',
        { count },
      ),
    })),
  }
}

export function bossRows(
  locale: DesktopLocale,
  query: string,
  acknowledged: boolean,
  enabled?: boolean,
) {
  if (!acknowledged) return []
  const terms = query.trim().toLowerCase().split(/\s+/)
  const page =
    desktopText(locale, 'settings.boss') + ' ' + desktopText(locale, 'settings.boss_keywords')
  return (
    [
      ['enabled', 'experiments.boss_title', 'experiments.boss_description'],
      ['panel', 'boss.employee_chats_in_panel', 'boss.employee_chats_in_panel_description'],
      ['groups', 'boss.employee_groups', 'boss.employee_groups_description'],
      ['style', 'boss.avatar_style', 'boss.avatar_style_description'],
      ['days', 'experiments.employee_search_window', 'boss.employee_search_description'],
    ] as const
  ).flatMap(([id, title, detail]) => {
    if (id !== 'enabled' && !enabled) return []
    const label = desktopText(locale, title)
    const description = desktopText(locale, detail)
    const text = [page, label, description].join(' ').toLowerCase()
    return terms.every((term) => text.includes(term)) ? [{ id, label, description }] : []
  })
}

export type BossEdit = { employeeSearchDays: number }

export async function saveSearchDays(
  client: WakuClient,
  before: number,
  edit: BossEdit,
  current: () => boolean,
) {
  const result = await client.request({ type: 'getSettings' })
  if (result.type !== 'settings' || !client.connected || !current())
    throw new Error('Boss settings unavailable.')
  if (
    !result.settings.boss_experiment_enabled ||
    result.settings.employee_chat_search_days !== before ||
    !days.includes(edit.employeeSearchDays)
  )
    throw new Error('Reload Boss settings.')
  const settings = { ...result.settings, employee_chat_search_days: edit.employeeSearchDays }
  const reply = await client.request({ type: 'updateSettings', settings })
  if (reply.type !== 'ack') throw new Error('Boss settings save failed.')
  return settings
}

export async function saveBossStyle(client: WakuClient, value: string) {
  if (!client.connected || !Object.hasOwn(styles, value))
    throw new Error('Avatar style unavailable.')
  const result = await bossRequest(client, {
    type: 'setAvatarStyle',
    sessionId: null,
    avatarStyle: value as Style,
  })
  if (result.type !== 'state' || result.state.identity.avatarStyle !== value)
    throw new Error('Avatar style save failed.')
}
