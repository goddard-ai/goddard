export type TerminalPalette = { background: string; foreground: string; ansi: string[] }

/** Read the terminal colors from the desktop's authored theme specifications. */
export function terminalPalettes(source: string): Record<string, TerminalPalette> {
  const aliases: Record<string, string> = {
    zenburn: 'zenburn_dark',
    poimandres: 'poimandres_dark',
    dracula: 'dracula_dark',
  }
  const result: Record<string, TerminalPalette> = {}
  const definitions = [...source.matchAll(/pub fn ([a-z_]+)\(\) -> Self\s*\{/g)]
  for (let index = 0; index < definitions.length; index++) {
    const match = definitions[index]!
    const body = source.slice(match.index, definitions[index + 1]?.index ?? source.length)
    if (!body.includes('Self::from_spec(ThemeSpec')) continue
    const background = body.match(/\bterminal:\s*(0x[0-9a-fA-F]{6})\b/)?.[1]
    const foreground = body.match(/\btext:\s*(0x[0-9a-fA-F]{6})\b/)?.[1]
    const ansi = body.match(/\bansi:\s*\[([^\]]+)\]/)?.[1]?.match(/0x[0-9a-fA-F]{6}\b/g)
    if (!background || !foreground || ansi?.length !== 16)
      throw new Error(`Cannot read terminal palette ${match[1]}.`)
    const css = (value: string) => `#${value.slice(2).toLowerCase()}`
    result[aliases[match[1]!] ?? match[1]!] = {
      background: css(background),
      foreground: css(foreground),
      ansi: ansi.map(css),
    }
  }
  if (!result.light || !result.dark) throw new Error('Default terminal palettes are unavailable.')
  return result
}
