import { expect, test } from 'bun:test'
import { chatIntroFor, readChatIntros, saveChatIntro } from './chat-intro-state'
import type { ChatRow } from './managed-chats'
import { desktopText } from './desktop-language'

function fixture() {
  const data = new Map<string, string>()
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
}
const local: ChatRow[] = [
  { role: 'boss', sessionId: 'one', identity: null },
  { role: 'counsel', sessionId: 'two', identity: null },
]
test('the first visit waits for preference import and the exact active managed session', () => {
  const fresh = readChatIntros('desktop', undefined, fixture())
  expect(chatIntroFor(local, 'one', null)).toBeUndefined()
  expect(chatIntroFor(local, 'retired', fresh)).toBeUndefined()
  expect(chatIntroFor(local, undefined, fresh)).toBeUndefined()
  expect(chatIntroFor([], 'two', fresh)).toBeUndefined()
  expect(chatIntroFor(local, 'two', fresh)?.role).toBe('counsel')
  expect(chatIntroFor(local, 'one', fresh)?.role).toBe('boss')
})
test('GPUI dismissals and One dismissals combine per role across hosts without modifying state.json', () => {
  const storage = fixture()
  const legacy = Object.freeze({ boss_intro_dismissed: true, counsel_intro_dismissed: false })
  const loaded = readChatIntros('desktop', legacy, storage)
  expect(chatIntroFor(local, 'one', loaded)).toBeUndefined()
  const remote: ChatRow[] = [{ role: 'counsel', sessionId: 'one', identity: null }]
  expect(chatIntroFor(remote, 'one', loaded)?.role).toBe('counsel')
  saveChatIntro('desktop', 'counsel', storage)
  expect(readChatIntros('desktop', legacy, storage)).toEqual({ boss: true, counsel: true })
  expect(readChatIntros('desktop', undefined, storage)).toEqual({ boss: false, counsel: true })
  expect(readChatIntros('another', undefined, storage)).toEqual({ boss: false, counsel: false })
  expect(legacy.counsel_intro_dismissed).toBe(false)
})
test('malformed preferences and unavailable storage do not suppress first visits', () => {
  const unavailable = () => {
    throw Error('storage unavailable')
  }
  expect(
    readChatIntros(
      'desktop',
      { boss_intro_dismissed: 'true', counsel_intro_dismissed: 1 },
      { getItem: unavailable },
    ),
  ).toEqual({ boss: false, counsel: false })
  expect(() => saveChatIntro('desktop', 'boss', { setItem: unavailable })).not.toThrow()
})
test('chat introductions use the desktop catalog in every supported language', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    for (const role of ['boss', 'counsel'] as const) {
      expect(desktopText(locale, `${role}.intro_title`)).toContain(
        role === 'boss' ? 'Boss' : 'Counsel',
      )
      expect(desktopText(locale, `${role}.intro_example`).length).toBeGreaterThan(10)
    }
    expect(desktopText(locale, 'boss.intro_start').length).toBeGreaterThan(0)
  }
})
