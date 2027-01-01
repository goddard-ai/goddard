import { DesktopLanguage, desktopText } from './desktop-language'
import { useContext } from 'react'
import type { DiffLine } from './diff-presentation'
import styles from './diff-code-row.style'

export function DiffCodeRow({
  line,
  openLine,
  markerFallback = false,
}: {
  line: DiffLine
  openLine?: () => void
  markerFallback?: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const isCode = line.kind === 'context' || line.kind === 'add' || line.kind === 'remove'
  return (
    <div
      role={openLine ? 'link' : undefined}
      tabIndex={openLine ? 0 : undefined}
      onClick={
        openLine
          ? (event) => {
              if (event.detail === 2) openLine()
            }
          : undefined
      }
      onKeyDown={
        openLine
          ? (event) => {
              if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                event.preventDefault()
                event.stopPropagation()
                openLine()
              }
            }
          : undefined
      }
      className={`${styles.row} ${line.kind === 'add' ? styles.added : line.kind === 'remove' ? styles.removed : line.kind === 'hunk' || line.kind === 'gap' ? styles.header : ''}`}
    >
      <span className={styles.gutter} aria-hidden="true">
        {line.newLine ??
          line.oldLine ??
          (markerFallback && line.kind === 'add'
            ? '+'
            : markerFallback && line.kind === 'remove'
              ? '-'
              : '')}
      </span>
      <span
        className={isCode ? `${styles.text} ${styles.selectable}` : styles.text}
        aria-label={
          line.kind === 'add'
            ? `${desktopText(locale, 'diff.status_added')}: ${line.text}`
            : line.kind === 'remove'
              ? `${desktopText(locale, 'diff.status_deleted')}: ${line.text}`
              : undefined
        }
      >
        {line.kind === 'gap'
          ? desktopText(locale, 'diff.unmodified_lines', { count: line.hiddenLines ?? 0 })
          : diffText(line)}
      </span>
    </div>
  )
}

export function diffText({ text, tokens }: DiffLine) {
  if (!tokens?.length) return text
  const parts = []
  let offset = 0
  for (const { start, end, kind } of tokens) {
    if (start > offset) parts.push(text.slice(offset, start))
    const className =
      kind === 'added' ? styles.inserted : kind === 'removed' ? styles.deleted : styles[kind]
    parts.push(
      <span key={start} className={className}>
        {text.slice(start, end)}
      </span>,
    )
    offset = end
  }
  if (offset < text.length) parts.push(text.slice(offset))
  return parts
}
