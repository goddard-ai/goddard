import type { Message } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

const weekdays = [
  'time.sunday',
  'time.monday',
  'time.tuesday',
  'time.wednesday',
  'time.thursday',
  'time.friday',
  'time.saturday',
] as const
const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec']

function ordinal(day: number) {
  if (day >= 11 && day <= 13) return 'th'
  return ['th', 'st', 'nd', 'rd'][day % 10] ?? 'th'
}

// The footer follows local calendar days, independent of the sidebar's day start.
export function messageTime(locale: DesktopLocale, seconds: number, now = new Date()) {
  const date = new Date(seconds * 1000)
  if (!Number.isFinite(date.getTime()) || seconds < 0) return ''
  const year = date.getFullYear(),
    month = date.getMonth() + 1,
    day = date.getDate()
  const hour = date.getHours(),
    minutes = String(date.getMinutes()).padStart(2, '0')
  const time =
    locale === 'en'
      ? `${hour % 12 || 12}:${minutes} ${hour < 12 ? 'AM' : 'PM'}`
      : `${String(hour).padStart(2, '0')}:${minutes}`
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate())
  if (date >= today) return time
  const monday = new Date(today)
  const yesterday = new Date(today)
  yesterday.setDate(today.getDate() - 1)
  if (date >= yesterday) return desktopText(locale, 'time.yesterday_at', { time })
  monday.setDate(today.getDate() - ((today.getDay() + 6) % 7))
  if (date >= monday) {
    const weekday = desktopText(locale, weekdays[date.getDay()]!)
    return desktopText(locale, 'time.weekday_at', { weekday, time })
  }
  const sameYear = year === now.getFullYear()
  if (locale !== 'en')
    return desktopText(locale, sameYear ? 'time.date_at' : 'time.full_date_at', {
      year,
      month,
      day,
      time,
    })
  return `${months[month - 1]} ${day}${ordinal(day)}${sameYear ? '' : ' ' + year}, ${time}`
}

// GPUI estimates from the terminal assistant part, counting Unicode scalars.
function responseSpeed(content: string, createdAt: number, completedAt: number) {
  if (!content) return null
  let characters = 0
  for (const _ of content) characters++
  return Math.floor(Math.ceil(characters / 4) / Math.max(1, completedAt - createdAt))
}

export function messageTiming(
  message: Pick<Message, 'role' | 'created_at' | 'content' | 'streaming'>,
  completedAt: number | null | undefined,
  showSpeed: boolean,
) {
  if (message.streaming || message.role === 'system') return null
  const assistant = message.role === 'assistant'
  const timestamp = assistant ? (completedAt ?? message.created_at) : message.created_at
  const rate =
    assistant && showSpeed ? responseSpeed(message.content, message.created_at, timestamp) : null
  return { timestamp, rate }
}
