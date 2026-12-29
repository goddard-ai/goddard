import { Input } from 'one/ui'
import { DesktopLanguage, desktopText, findStatus, type FindResult } from './desktop-language'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { terminalFindMatcher } from './terminal-find-shortcuts'
import styles from './terminal-find.style'

const Button = createButton(styles.button)
export function TerminalFind({
  query,
  focusRequest,
  result,
  search,
  close,
}: {
  query: string
  focusRequest: number
  result?: FindResult
  search: (text: string, step: number) => void
  close: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const input = useRef<HTMLInputElement>(null)
  const keys = useRef<ReturnType<typeof terminalFindMatcher> | null>(null)
  useEffect(() => {
    const matcher = terminalFindMatcher(desktopShortcutProfile())
    keys.current = matcher
    window.addEventListener('blur', matcher.reset)
    return () => {
      window.removeEventListener('blur', matcher.reset)
      keys.current = null
    }
  }, [])
  useEffect(() => {
    input.current?.focus()
    input.current?.select?.()
  }, [focusRequest])
  return (
    <div
      className={styles.bar}
      role="search"
      aria-label="Find in terminal"
      onBlur={() => keys.current?.reset()}
      onKeyDown={(event) => {
        const action = keys.current?.match(event.nativeEvent, event.target === input.current)
        if (!action) return
        event.stopPropagation()
        event.preventDefault()
        if (action === 'close') close()
        else if (action === 'find-next' || action === 'find-previous')
          search(query, action === 'find-next' ? 1 : -1)
        else if (action === 'find') {
          input.current?.focus()
          input.current?.select?.()
        }
      }}
    >
      <Input
        ref={input}
        autoFocus
        className={styles.input}
        aria-label={desktopText(locale, 'input.find')}
        placeholder={desktopText(locale, 'input.find')}
        value={query}
        onValueChange={(text) => search(text, 0)}
      />
      <span role="status" className={styles.count}>
        {findStatus(locale, query, result)}
      </span>
      {(['find.previous_match', 'find.next_match', 'find.close'] as const).map((label, index) => (
        <Button
          key={label}
          type="button"
          aria-label={desktopText(locale, label)}
          onClick={() => (index === 2 ? close() : search(query, index === 0 ? -1 : 1))}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path
              d={['m5 12 7-7 7 7 M12 19V5', 'M12 5v14 m7-7-7 7-7-7', 'm6 6 12 12M18 6 6 18'][index]}
            />
          </svg>
        </Button>
      ))}
    </div>
  )
}
