import { expect, test } from 'bun:test'
import { messageTime, messageTiming } from './message-time'
import { desktopText } from './desktop-language'
import { appearanceRows } from './appearance-settings'
import { defaultFonts } from './desktop-font'

const now = new Date(2026, 11, 31, 12)
function stamp(day: number, hour = 9, year = 2026) {
  return new Date(year, 11, day, hour, 5).getTime() / 1000
}

test('timestamps use local days, Monday weeks, and the desktop ordinal date format', () => {
  expect(messageTime('en', stamp(31, 0), now)).toBe('12:05 AM')
  expect(messageTime('en', stamp(31, 12), now)).toBe('12:05 PM')
  expect(messageTime('en', stamp(30, 23), now)).toBe('Yesterday 11:05 PM')
  expect(messageTime('en', stamp(28), now)).toBe('Monday 9:05 AM')
  expect(messageTime('en', stamp(27), now)).toBe('Dec 27th, 9:05 AM')
  expect(messageTime('en', stamp(27), new Date(2026, 11, 28, 1))).toBe('Yesterday 9:05 AM')
  for (const suffix of ['1st', '2nd', '3rd', '11th', '12th', '13th', '21st', '22nd', '23rd']) {
    expect(messageTime('en', stamp(parseInt(suffix)), now)).toBe('Dec ' + suffix + ', 9:05 AM')
  }
  expect(messageTime('en', stamp(31, 15, 2025), now)).toBe('Dec 31st 2025, 3:05 PM')
  expect(messageTime('en', Number.MAX_SAFE_INTEGER, now)).toBe('')
})

test('Japanese and Simplified Chinese timestamps use translated weekdays and 24-hour times', () => {
  expect(messageTime('ja', stamp(31), now)).toBe('09:05')
  expect(messageTime('ja', stamp(30), now)).toBe('昨日 09:05')
  expect(messageTime('zh-CN', stamp(30), now)).toBe('昨天 09:05')
  expect(messageTime('ja', stamp(28), now)).toBe('月曜日 09:05')
  expect(messageTime('zh-CN', stamp(28, 19), now)).toBe('周一 19:05')
  expect(messageTime('zh-CN', stamp(27), now)).toBe('12月27日 09:05')
  expect(messageTime('ja', stamp(27, 13, 2025), now)).toBe('2025年12月27日 13:05')
})

test('only settled assistant footers use completion time and optional Unicode scalar estimates', () => {
  const answer = {
    role: 'assistant',
    created_at: 40,
    streaming: false,
    content: '𐐀𐐀𐐀𐐀abcdefgh',
  } as const
  expect(messageTiming(answer, 42, true)).toEqual({ timestamp: 42, rate: 1 })
  expect(messageTiming(answer, 42, false)).toEqual({ timestamp: 42, rate: null })
  expect(messageTiming(answer, null, true)).toEqual({ timestamp: 40, rate: 3 })
  expect(messageTiming({ ...answer, content: 'abcde' }, 39, true)).toEqual({ timestamp: 39, rate: 2 })
  expect(messageTiming(answer, 90, true)).toEqual({ timestamp: 90, rate: 0 })
  expect(messageTiming({ ...answer, content: '' }, 41, true)?.rate).toBeNull()
  expect(messageTiming({ ...answer, role: 'user' }, 42, true)).toEqual({ timestamp: 40, rate: null })
  expect(messageTiming({ ...answer, role: 'system' }, 42, true)).toBeNull()
  expect(messageTiming({ ...answer, streaming: true }, 42, true)).toBeNull()
})

test('response speed precedes Markdown under Transcript in all desktop languages', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const rows = appearanceRows(locale, desktopText(locale, 'settings.group_transcript'), defaultFonts)
    expect(rows.filter((row) => row.transcript).map((row) => row.field)).toEqual([
      'guidedReading',
      'compactOnSend',
      'showResponseTokenSpeed',
      'markdown',
    ])
  }
})
