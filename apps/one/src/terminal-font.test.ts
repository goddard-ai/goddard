import { expect, test } from 'bun:test'
import { terminalFont, terminalHtmlWithFont } from './terminal-font'

test('terminal font follows code settings unless a terminal size is set', () => {
  expect(terminalFont({})).toEqual({ family: null, size: 13 })
  expect(terminalFont({ code_font_family: '  Mono  ', code_font_size: 15 })).toEqual({
    family: 'Mono',
    size: 15,
  })
  expect(terminalFont({ code_font_size: 15, terminal_font_size: 40 })).toEqual({
    family: null,
    size: 24,
  })
  expect(terminalFont({ code_font_size: 15, terminal_font_size: Number.NaN })).toEqual({
    family: null,
    size: 15,
  })
})

test('font settings cannot break out of the renderer script', () => {
  const html = terminalHtmlWithFont('<script type="module">start()</script>', {
    family: '</script><script>bad()</script>',
    size: 13,
  })
  expect(html).not.toContain('</script><script>bad()')
  expect(html).toContain('\\u003c/script>')
  expect(() => terminalHtmlWithFont('missing', { family: null, size: 13 })).toThrow('invalid')
})
