import { createContext, useContext, useMemo, type ReactNode } from 'react'
import type { Message } from '@waku/client'
import { DesktopLanguage } from './desktop-language'
import { messageTime, messageTiming } from './message-time'
import styles from './message-footer.style'

export const ResponseSpeed = createContext(false)

export function MessageFooter({
  message,
  completedAt,
  children,
}: {
  message: Message
  completedAt?: number | null
  children: ReactNode
}) {
  const locale = useContext(DesktopLanguage)
  const speed = useContext(ResponseSpeed)
  const assistant = message.role === 'assistant'
  const { role, content, created_at, streaming } = message
  const timing = useMemo(
    () => messageTiming({ role, content, created_at, streaming }, completedAt, speed),
    [role, content, created_at, streaming, completedAt, speed],
  )
  const time = timing && (
    <span className={styles.timestamp}>
      {messageTime(locale, timing.timestamp)}
      {timing.rate !== null ? ` · ${timing.rate} tok/s` : ''}
    </span>
  )
  return (
    <div data-message-actions="true" data-author={message.role} className={styles.actions}>
      {!assistant && time}
      {children}
      {assistant && time}
    </div>
  )
}
