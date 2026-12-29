import type { terminalGridBindings } from './terminal-find-shortcuts'

export type TerminalFont = { family: string | null; size: number }

/** Match the desktop preference: an unset terminal size follows the code size. */
export function terminalFont(settings: {
  code_font_family?: unknown
  code_font_size?: unknown
  terminal_font_size?: unknown
}): TerminalFont {
  const size = (value: unknown, fallback: number) =>
    typeof value === 'number' && Number.isFinite(value)
      ? Math.min(24, Math.max(9, value))
      : fallback
  const codeSize = size(settings.code_font_size, 13)
  return {
    family:
      typeof settings.code_font_family === 'string'
        ? settings.code_font_family.trim() || null
        : null,
    size: size(settings.terminal_font_size, codeSize),
  }
}

/** Install settings before the renderer measures its cell dimensions. */
export function terminalHtmlWithFont(
  html: string,
  font: TerminalFont,
  theme?: { mode: 'system' | 'light' | 'dark'; light: string; dark: string },
  shortcuts?: ReturnType<typeof terminalGridBindings>,
): string {
  const marker = '<script type="module">'
  if (!html.includes(marker)) throw new Error('Terminal renderer assets are invalid.')
  const json = JSON.stringify(font).replaceAll('<', '\\u003c')
  const themeJson = JSON.stringify(theme ?? null).replaceAll('<', '\\u003c')
  const bindings = JSON.stringify(shortcuts ?? null).replaceAll('<', '\\u003c')
  return html.replace(
    marker,
    () => `${marker}window.terminalFont=${json};window.terminalTheme=${themeJson};window.terminalShortcuts=${bindings};`,
  )
}
