import { test, expect } from 'bun:test'
import {
  handoffPrompt,
  promptLanding,
  promptSubmitted,
  watchPromptSubmissions,
  promptEndSpace,
  sentPromptIndex,
  type SentPrompt,
} from './prompt-landing'
import type { PresentedRow } from './transcript-tail'
import { desktopText } from './desktop-language'
import { defaultFonts } from './desktop-font'
import { appearanceRows } from './appearance-settings'
import { sidebarSettings } from './display-preferences'

const prompt = { messageId: 'mine', turnId: 'next', hidden: false }
const settings = { compactOnSend: false, keepScrollOnSend: false }

test('new prompts reserve a screen by default while hidden continuations and compact sends follow immediately', () => {
  expect(promptLanding(settings, false, false, true, false)).toBe('top')
  expect(promptLanding(settings, true, true, false, false)).toBe('tail')
  expect(promptLanding({ ...settings, compactOnSend: true }, false, true, false, true)).toBe('tail')
})

test('keep scroll distinguishes a reader in history from a reader watching the latest turn', () => {
  for (const compactOnSend of [false, true]) {
    const prefs = { compactOnSend, keepScrollOnSend: true }
    const normal = compactOnSend ? 'tail' : 'top'
    expect(promptLanding(prefs, false, false, true, false)).toBe('hold')
    expect(promptLanding(prefs, false, undefined, true, false)).toBe('hold')
    expect(promptLanding(prefs, false, undefined, false, false)).toBe(normal)
    expect(promptLanding(prefs, false, false, true, true)).toBe(normal)
    expect(promptLanding(prefs, false, true, true, false)).toBe(normal)
  }
})

test('measurements consume only the current turn reserve and survive missing streaming frames', () => {
  const keys = ['old', 'prompt', 'reply', 'working']
  const frames = new Map([
    ['old', { height: 500 }],
    ['prompt', { height: 100 }],
    ['working', { height: 30 }],
  ])
  expect(promptEndSpace(keys, 1, frames, 600)).toBeUndefined()
  expect(promptEndSpace(keys, 1, frames, 600, 350)).toBe(350)
  frames.set('reply', { height: 200 })
  expect(promptEndSpace(keys, 1, frames, 600)).toBe(270)
  expect(promptEndSpace(keys, 1, frames, 800)).toBe(470)
  expect(promptEndSpace(keys.slice(0, -1), 1, frames, 600)).toBe(300)
  expect(promptEndSpace(keys, -1, frames, 600)).toBe(0)
  frames.delete('prompt')
  frames.set('reply', { height: 700 })
  expect(promptEndSpace(keys, 1, frames, 600)).toBe(0)
})

test('landing waits for the submitted user row, not another turn or a queued placeholder', () => {
  const row = (id: string, turn_id: string, role = 'user') =>
    ({ kind: 'message', message: { id, turn_id, role } }) as PresentedRow
  const rows = [row('mine', 'older'), row('other', 'next'), row('mine', 'next', 'assistant')]
  expect(sentPromptIndex(rows, prompt)).toBe(-1)
  expect(sentPromptIndex([...rows, row('mine', 'next')], prompt)).toBe(3)
})

test('only the matching daemon and task observe sends, including first prompts before mount', () => {
  const client = {},
    other = {}
  const events: SentPrompt[] = []
  const stop = watchPromptSubmissions(client, 'a', (p) => events.push(p))
  promptSubmitted(other, 'a', prompt, false)
  promptSubmitted(client, 'b', prompt, true)
  expect(events).toEqual([])
  promptSubmitted(client, 'a', prompt, false)
  expect(events).toEqual([prompt])
  stop()
  promptSubmitted(client, 'a', prompt, false)
  watchPromptSubmissions(client, 'b', (p) => events.push(p))()
  watchPromptSubmissions(client, 'b', (p) => events.push(p))()
  expect(events).toEqual([prompt, prompt])
})

test('localized send settings appear in their original groups and menu order', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const rows = appearanceRows(
      locale,
      desktopText(locale, 'settings.transcript_prompt_position'),
      defaultFonts,
    )
    const picker = rows.find((row) => row.field === 'compactOnSend')
    expect(picker?.transcript).toBe(true)
    expect(picker?.options.map((o) => o.value)).toEqual(['false', 'true'])
    expect(
      sidebarSettings(locale, desktopText(locale, 'settings.transcript_keep_scroll_on_send')).map(
        (r) => r.field,
      ),
    ).toContain('keepScrollOnSend')
  }
})

test('only the submitting view can return from history on acknowledgement and hand off the chosen mode once', () => {
  const client = {}
  const visits: string[] = []
  const observe = () =>
    watchPromptSubmissions(
      client,
      'task',
      (_p, resume) => visits.push(resume ?? 'waiting'),
      (p) => {
        visits.push('accepted')
        handoffPrompt(client, 'task', p, 'top')
      },
    )
  const stop = observe()
  const stale = promptSubmitted(client, 'task', prompt, false)
  stop()
  const next = observe()
  stale()
  expect(visits).toEqual(['waiting'])
  const ack = promptSubmitted(client, 'task', prompt, false)
  expect(visits).toEqual(['waiting', 'waiting'])
  ack()
  next()
  observe()()
  observe()()
  expect(visits).toEqual(['waiting', 'waiting', 'accepted', 'top'])
})

test('a newer send replaces a draft handoff without consuming another task on the same host', () => {
  const client = {}
  const ids: string[] = []
  promptSubmitted(client, 'one', prompt, true)
  promptSubmitted(client, 'two', { ...prompt, messageId: 'two' }, true)
  promptSubmitted(client, 'one', { ...prompt, messageId: 'new' }, true)
  for (const task of ['two', 'one']) watchPromptSubmissions(client, task, (p) => ids.push(p.messageId))()
  expect(ids).toEqual(['two', 'new'])
})
