import { desktopText, type DesktopLocale } from './desktop-language'
import { shortcutLabel } from './shortcut-sequence'
import { checkoutCommands, type TerminalActions } from './terminal-checkout'
import type { terminalShortcuts } from './terminal-shortcuts'

type Command = {
  id: string
  label: string
  hint?: string
  keywords: string
  run(): void
}

export function terminalPaletteCommands(
  locale: DesktopLocale,
  bindings: ReturnType<typeof terminalShortcuts> | undefined,
  focused: TerminalActions | undefined,
  splitSurface: (down: boolean) => void,
) {
  const commands: Command[] = []
  for (const [direction, down] of [
    ['right', false],
    ['down', true],
  ] as const) {
    const action = down ? 'split-down' : 'split'
    const keys = bindings?.findLast((binding) => binding.action === action)?.keys
    commands.push({
      id: 'terminal-split-' + direction,
      label: desktopText(locale, down ? 'terminal.split_down' : 'terminal.split_right'),
      hint: keys && shortcutLabel(keys),
      keywords:
        'split terminal ' +
        direction +
        (down ? ' vertical' : ' horizontal') +
        ' pane shell console',
      run: () => (focused ? focused.split(down) : splitSurface(down)),
    })
  }
  if (!focused) return commands
  commands.push({
    id: 'terminal-scrollback',
    label: desktopText(locale, 'terminal.copy_scrollback'),
    keywords: 'terminal copy scrollback history output clipboard text',
    run: () => focused.copyScrollback(),
  })
  for (const [target, key, keywords] of checkoutCommands)
    commands.push({
      id: 'terminal-' + target,
      label: desktopText(locale, key),
      keywords,
      run: () => focused.navigate(target),
    })
  return commands
}
