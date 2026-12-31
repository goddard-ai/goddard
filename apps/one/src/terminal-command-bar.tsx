import { TextArea } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useContext, useLayoutEffect, useRef } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { terminalCommandKey, type createTerminalCommand } from './terminal-command'
import styles from './terminal-command-bar.style'

export function TerminalCommandBar({
  bar,
  focus,
}: {
  bar: ReturnType<typeof createTerminalCommand>
  focus: number
}) {
  const locale = useContext(DesktopLanguage)
  const input = useRef<HTMLTextAreaElement>(null)
  const { text, phase, error, bracketed, provider } = useSnapshot(bar.state)
  const busy = phase === 'generating' || phase === 'sending'
  useLayoutEffect(() => {
    input.current?.focus()
  }, [bar, focus])
  useLayoutEffect(() => () => bar.dispose(), [bar])
  const blocked = phase === 'review' && !bracketed && text.includes('\n')
  const hints = []
  if (phase === 'generating') hints.push(desktopText(locale, 'terminal_command.generating'))
  if (phase === 'sending') hints.push(desktopText(locale, 'terminal_command.sending'))
  if (phase === 'describe') hints.push('↵ ' + desktopText(locale, 'terminal_command.generate'))
  if (phase === 'review') {
    hints.push(desktopText(locale, 'terminal_command.via', { provider }))
    if (blocked) hints.push(desktopText(locale, 'terminal_command.multiline_blocked'))
    else {
      hints.push('↵ ' + desktopText(locale, 'terminal_command.insert'))
      hints.push('⌘↵ ' + desktopText(locale, 'terminal_command.run'))
    }
  }
  if (!blocked) hints.push('Esc ' + desktopText(locale, 'terminal_command.dismiss'))
  return (
    <div className={styles.bar} onMouseDown={(event) => event.stopPropagation()}>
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
          onKeyDown={(event) => {
            const action = terminalCommandKey(event, event.nativeEvent.isComposing)
            event.stopPropagation()
            if (!action) return
            event.preventDefault()
            if (event.repeat) return
            if (action === 'dismiss') bar.dismiss()
            else void bar.confirm(action === 'run')
          }}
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
