import { expect, test } from 'bun:test'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { GhosttyCore } from '@wterm/ghostty'
import { terminalPalettes } from '../scripts/terminal-palettes'
import { activeTerminalPalette, terminalPaletteSequence } from '../terminal/palette'

const source = fileURLToPath(new URL('../../../crates/waku-ui/src/theme.rs', import.meta.url))

test('terminal palettes follow the desktop theme definitions and selected mode', () => {
  const palettes = terminalPalettes(readFileSync(source, 'utf8'))
  expect(Object.keys(palettes)).toHaveLength(18)
  expect(palettes.dark).toMatchObject({ background: '#151515', foreground: '#e2e2e2' })
  expect(palettes.light).toMatchObject({ background: '#ffffff', foreground: '#242424' })
  expect(palettes.zenburn_dark?.ansi).toHaveLength(16)
  const theme = { mode: 'system' as const, light: 'github_light', dark: 'gruvbox_dark' }
  expect(activeTerminalPalette(palettes, theme, true)).toBe(palettes.gruvbox_dark)
  expect(activeTerminalPalette(palettes, theme, false)).toBe(palettes.github_light)
  expect(activeTerminalPalette(palettes, { ...theme, mode: 'dark', dark: 'unknown' }, false)).toBe(
    palettes.dark,
  )
})

test('the terminal core applies the selected ANSI palette', async () => {
  const palettes = terminalPalettes(readFileSync(source, 'utf8'))
  const palette = palettes.dark!
  const wasm = readFileSync(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  const core = await GhosttyCore.load({
    wasmPath: `data:application/wasm;base64,${wasm.toString('base64')}`,
  })
  core.init(80, 24)
  core.writeString(`${terminalPaletteSequence(palette)}\x1b[31mX`)
  expect(core.getCell(0, 0).fgRgb).toBe(Number.parseInt(palette.ansi[1]!.slice(1), 16))
})
