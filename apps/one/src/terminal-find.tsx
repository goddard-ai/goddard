import { Input } from 'one/ui'
import { DesktopLanguage, desktopText, findStatus, type FindResult } from './desktop-language'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef } from 'react'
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
  useEffect(() => {
    input.current?.focus()
    input.current?.select?.()
  }, [focusRequest])
  return (
    <div
      className={styles.bar}
      role="search"
      aria-label="Find in terminal"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return
        if (event.key === 'Escape') close()
        else if (event.key === 'Enter' && event.target === input.current)
          search(query, event.shiftKey ? -1 : 1)
        else if (event.metaKey && event.key.toLowerCase() === 'f') {
          input.current?.focus()
          input.current?.select?.()
        } else return
        event.stopPropagation()
        event.preventDefault()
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
