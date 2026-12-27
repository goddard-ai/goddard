import { desktopText, type DesktopLocale } from './desktop-language'

export function sidebarAge(
  startedAt: number | undefined,
  now: number,
  locale: DesktopLocale = 'en',
) {
  if (startedAt === undefined) return null
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000))
  if (seconds < 60) return desktopText(locale, 'sidebar.just_now')
  if (seconds < 3600)
    return desktopText(locale, 'sidebar.minutes_ago', { count: Math.floor(seconds / 60) })
  if (seconds < 86400)
    return desktopText(locale, 'sidebar.hours_ago', { count: Math.floor(seconds / 3600) })
  return desktopText(locale, 'sidebar.days_ago', { count: Math.floor(seconds / 86400) })
}
