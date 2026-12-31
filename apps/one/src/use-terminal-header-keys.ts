import { useEffect, useRef } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { optionLetter, shortcutSequence } from './shortcut-sequence'
import { terminalDockBindings, type DockAction } from './terminal-dock-shortcuts'

type HeaderKey = Parameters<typeof optionLetter>[0] & {
  nativeEvent: Pick<KeyboardEvent, 'isComposing'>
  preventDefault(): void
  stopPropagation(): void
}

export function useTerminalHeaderKeys() {
  const handler = useRef<
    ((event: HeaderKey, id: string, floating: boolean) => DockAction | null) | null
  >(null)
  useEffect(() => {
    const bindings = terminalDockBindings(desktopShortcutProfile())
    const side = terminalDockBindings().filter((row) => row.action === 'dismiss-docked')
    const sequence = shortcutSequence<DockAction>()
    let pane = ''
    handler.current = (event, id, floating) => {
      if (pane !== id) sequence.reset()
      pane = id
      if (
        event.defaultPrevented ||
        document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"]')
      ) {
        sequence.reset()
        return null
      }
      const action = sequence.match(
        optionLetter(event),
        event.nativeEvent.isComposing,
        floating ? bindings : side,
      )
      if (!action) return null
      event.preventDefault()
      event.stopPropagation()
      return action === 'prefix' ? null : action
    }
    window.addEventListener('blur', sequence.reset)
    document.addEventListener('focusout', sequence.reset)
    return () => {
      handler.current = null
      window.removeEventListener('blur', sequence.reset)
      document.removeEventListener('focusout', sequence.reset)
    }
  }, [])
  return handler
}
