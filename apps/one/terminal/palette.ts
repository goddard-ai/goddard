export type TerminalPalette = { background: string; foreground: string; ansi: string[] }
export type TerminalTheme = { mode: 'system' | 'light' | 'dark'; light: string; dark: string }

export function activeTerminalPalette(
  palettes: Record<string, TerminalPalette>,
  theme: TerminalTheme,
  systemDark: boolean,
): TerminalPalette {
  const dark = theme.mode === 'dark' || (theme.mode === 'system' && systemDark)
  return palettes[dark ? theme.dark : theme.light] ?? palettes[dark ? 'dark' : 'light']!
}

/** OSC 4 sets indexed colors in Ghostty, including cells already on screen. */
export function terminalPaletteSequence(palette: TerminalPalette): string {
  return palette.ansi.map((color, index) => `\x1b]4;${index};${color}\x07`).join('')
}
