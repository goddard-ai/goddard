import { expect, test } from 'bun:test'
import { guidedProse } from './guided-prose'
import {
  importedGuidedReading,
  restoreGuidedReading,
  saveGuidedReading,
  guidedReading,
} from './guided-reading'

test('guided reading follows desktop fixation and saccade across runs and resets per paragraph and cell', () => {
  expect(guidedProse('hello, world', 3, 10)).toBe('**he**llo, world')
  expect(guidedProse('one two three four', 3, 10)).toBe('**on**e two **th**ree four')
  expect(guidedProse('one **two** three four', 3, 10)).toBe('**on**e **two** **th**ree four')
  expect(guidedProse('hello `code` world', 3, 10)).toBe('**he**llo `code` **wo**rld')
  expect(guidedProse('hello world\n\nhello world', 5, 50)).toBe('**hel**lo world\n\n**hel**lo world')
  expect(guidedProse('|first|next|\n|---|---|\n|word|two|', 1, 50)).toBe(
    '|**f**irst|**n**ext|\n|---|---|\n|**w**ord|**t**wo|',
  )
})

test('fixation respects grapheme boundaries and avoids joining scripts', () => {
  expect(guidedProse('e\u0301cole', 1, 10)).toBe('**e\u0301**cole')
  expect(guidedProse('🎨 Καλημέρα', 3, 10)).toBe('🎨 **Καλη**μέρα')
  expect(guidedProse('Привет', 3, 10)).toBe('**При**вет')
  expect(guidedProse('العربية 日本語', 3, 10)).toBe('العربية 日本語')
})

test('preserves code, math, reference identifiers, autolinks and link destinations', () => {
  for (const raw of [
    'www.example.com',
    'hello &amp; bye',
    'hello \\*world\\*',
    'https://example.org/path',
    '[hello][]\n\n[hello]: /target',
    '    code',
    '```js\nlet x = 1\n```',
    '$alpha * beta * gamma$',
    '$$alpha\nbeta$$',
    String.raw`\(alpha\)`,
    '# Heading',
    '<span>hello</span>',
    '![picture](url)',
  ])
    expect(guidedProse(raw, 3, 10)).toBe(raw)
  expect(guidedProse('[hello](https://example.org)', 3, 10)).toBe('[**he**llo](https://example.org)')
  expect(guidedProse('$alpha$ hello', 3, 10)).toBe('$alpha$ **he**llo')
})

test('desktop defaults and clamping, per-owner overrides, retention across toggles and write failures', () => {
  const base = importedGuidedReading({})
  expect(base).toEqual({ enabled: false, fixation: 3, saccade: 10, opacity: 100 })
  const imported = importedGuidedReading({
    guided_reading_enabled: true,
    guided_reading_fixation: 8,
    guided_reading_saccade: 25,
    guided_reading_opacity: -5,
  })
  expect(imported).toEqual({ enabled: true, fixation: 5, saccade: 30, opacity: 0 })
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  }
  restoreGuidedReading('first', imported, storage)
  saveGuidedReading('first', 'saccade', '50', storage)
  saveGuidedReading('first', 'enabled', 'false', storage)
  restoreGuidedReading('second', base, storage)
  expect({ ...guidedReading }).toEqual(base)
  restoreGuidedReading('first', imported, storage)
  expect({ ...guidedReading }).toEqual({ ...imported, enabled: false, saccade: 50 })
  expect(() =>
    saveGuidedReading('first', 'saccade', '10', {
      setItem() {
        throw Error('full')
      },
    }),
  ).toThrow('full')
  expect(guidedReading.saccade).toBe(50)
  restoreGuidedReading('second', base, storage)
})
