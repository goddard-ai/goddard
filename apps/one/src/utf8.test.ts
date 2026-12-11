import { expect, test } from 'bun:test'
import { utf8Length } from './utf8'

test('counts UTF-8 bytes including astral characters and unpaired surrogates', () => {
  for (const text of ['', 'abc', 'é', '水', '😀', 'a\ud800b']) {
    expect(utf8Length(text)).toBe(new TextEncoder().encode(text).length)
  }
})
