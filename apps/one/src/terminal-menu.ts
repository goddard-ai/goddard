import { terminalPaste } from './terminal-paste'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { GitRowAction } from './git-row-menu'
import type { TerminalBridge } from './terminal-bridge'

type Host = {
  input: ReturnType<TerminalBridge['commandTarget']>
  active: () => boolean
  clipboard: () => string | null
  copy: (text: string) => Promise<boolean>
  preparePaste: () => Promise<unknown>
  selectAll: () => Promise<unknown>
  generate: () => void
  error: (message: string) => void
}

export function terminalMenu(body: object, locale: DesktopLocale, host: Host) {
  const { x, y, selection } = body as Record<string, unknown>
  if (
    typeof x !== 'number' ||
    typeof y !== 'number' ||
    !Number.isFinite(x) ||
    !Number.isFinite(y) ||
    x < 0 ||
    y < 0 ||
    typeof selection !== 'string'
  )
    return null
  const { input } = host
  const actions: GitRowAction[] = [
    {
      label: desktopText(locale, 'menu.copy'),
      shortcut: '⌘C',
      disabled: !selection,
      async run() {
        if (!host.active() || !selection) return
        try {
          if (await host.copy(selection)) return
        } catch {}
        host.error('Could not copy to clipboard.')
      },
    },
    {
      label: desktopText(locale, 'menu.paste'),
      shortcut: '⌘V',
      disabled: !input || !host.clipboard(),
      async run() {
        if (!input?.current() || !host.active()) return
        try {
          // Re-read on activation. Only the paste mode crosses back from WebKit.
          const text = host.clipboard()
          if (!text) return
          const bracketed = await input.mode(host.preparePaste)
          if (!host.active() || !input.current() || typeof bracketed !== 'boolean') return
          await input.insert(terminalPaste(text, bracketed))
        } catch (cause) {
          if (host.active()) host.error(cause instanceof Error ? cause.message : 'Paste failed.')
        }
      },
    },
    {
      label: desktopText(locale, 'terminal_command.open'),
      shortcut: '⌘I',
      separatorBefore: true,
      disabled: !input,
      run() {
        if (input?.current() && host.active()) host.generate()
      },
    },
    {
      label: desktopText(locale, 'menu.select_all'),
      shortcut: '⌘A',
      separatorBefore: true,
      disabled: !input,
      async run() {
        if (!input?.current() || !host.active()) return
        try {
          await host.selectAll()
        } catch {
          if (host.active()) host.error('Could not select terminal output.')
        }
      },
    },
  ]
  return { x, y, actions, label: desktopText(locale, 'right_panel.terminal') }
}
