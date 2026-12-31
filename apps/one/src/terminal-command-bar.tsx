import { TextArea } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { terminalCommandShortcuts } from './terminal-command-shortcuts'
import type { createTerminalCommand } from './terminal-command'
import styles from './terminal-command-bar.style'

export function TerminalCommandBar({
  bar,
  focus,
  floating,
  close,
}: {
  bar: ReturnType<typeof createTerminalCommand>
  focus: number
  floating: boolean
  close: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const input = useRef<HTMLTextAreaElement>(null)
  const { text, phase, error, bracketed, provider } = useSnapshot(bar.state)
  const [keys, setKeys] = useState<ReturnType<typeof terminalCommandShortcuts>>()
  useEffect(() => {
    const shortcuts = terminalCommandShortcuts(desktopShortcutProfile(), floating)
    setKeys(shortcuts)
    window.addEventListener('blur', shortcuts.reset)
    return () => window.removeEventListener('blur', shortcuts.reset)
  }, [bar, floating])
  // A partially typed Run shortcut must never apply to newly generated or edited text.
  useLayoutEffect(() => keys?.reset(), [keys, bar, focus, phase, text])
  const busy = phase === 'generating' || phase === 'sending'
  useLayoutEffect(() => {
    input.current?.focus()
  }, [bar, focus])
  useLayoutEffect(() => () => bar.dispose(), [bar])
  const blocked = phase === 'review' && !bracketed && text.includes('\n')
  const hints: string[] = []
  function hint(action: 'confirm' | 'run' | 'dismiss', label: string) {
    const key = keys?.hint(action)
    if (key) hints.push(key + ' ' + label)
  }
  if (phase === 'generating') hints.push(desktopText(locale, 'terminal_command.generating'))
  if (phase === 'sending') hints.push(desktopText(locale, 'terminal_command.sending'))
  if (phase === 'describe') hint('confirm', desktopText(locale, 'terminal_command.generate'))
  if (phase === 'review') {
    hints.push(desktopText(locale, 'terminal_command.via', { provider }))
    if (blocked) hints.push(desktopText(locale, 'terminal_command.multiline_blocked'))
    else {
      hint('confirm', desktopText(locale, 'terminal_command.insert'))
      hint('run', desktopText(locale, 'terminal_command.run'))
    }
  }
  if (!blocked) hint('dismiss', desktopText(locale, 'terminal_command.dismiss'))
  return (
    <div
      className={styles.bar}
      onMouseDown={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        event.stopPropagation()
        const action = keys?.match(
          event,
          event.nativeEvent.isComposing,
          event.target === input.current,
        )
        if (!action) return
        event.preventDefault()
        if (action === 'close') close()
        else if (action === 'dismiss') bar.dismiss()
        else if (action !== 'prefix') void bar.confirm(action === 'run')
      }}
    >
      <div className={styles.row}>
        <img src="/sparkle.svg" alt="" className={styles.icon} />
        <TextArea
          ref={input}
          autoFocus
          aria-label={desktopText(locale, 'terminal_command.open')}
          placeholder={desktopText(locale, 'terminal_command.placeholder')}
          className={styles.input}
          rows={Math.min(4, text.split('\n').length)}
          value={text}
          readOnly={busy || phase === 'unconfirmed'}
          aria-busy={busy}
          onValueChange={(value) => {
            if (bar.state.phase !== 'describe' && bar.state.phase !== 'review') return
            bar.state.text = value
            bar.state.error = ''
          }}
          onBlur={() => keys?.reset()}
        />
      </div>
      {error && (
        <div role="alert" className={styles.error}>
          {error}
        </div>
      )}
      <div role="status" className={styles.footer}>
        {hints.join(' · ')}
      </div>
    </div>
  )
}
