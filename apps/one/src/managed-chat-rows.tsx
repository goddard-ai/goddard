import { useContext } from 'react'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession } from '@waku/client'
import type { ChatRole, ChatRow } from './managed-chats'
import { DesktopLanguage, desktopText } from './desktop-language'
import { SenderAvatar } from './message-source'
import { TaskStatus } from './task-status'
import styles from './managed-chat-rows.style'

const ChatButton = createButton(() => styles.row)

export function ManagedChatRows({
  rows,
  sessions,
  selected,
  unread,
  open,
}: {
  rows: readonly ChatRow[]
  sessions: readonly AgentSession[]
  selected?: string | null
  unread: (task: AgentSession) => boolean
  open: (role: ChatRole) => void
}) {
  const locale = useContext(DesktopLanguage)
  if (!rows.length) return null
  return (
    <div className={styles.group}>
      {rows.map(({ role, sessionId, identity }) => {
        const task = sessionId ? sessions.find((item) => item.id === sessionId) : undefined
        const name = identity?.name ?? desktopText(locale, 'counsel.title')
        return (
          <ChatButton
            key={role}
            type="button"
            aria-label={name}
            aria-current={sessionId && selected === sessionId ? 'true' : undefined}
            onClick={() => open(role)}
          >
            {identity ? (
              <SenderAvatar
                key={identity.avatarSeed + ':' + identity.avatarStyle}
                identity={identity}
                sidebar
              />
            ) : (
              <svg
                width="24"
                height="24"
                viewBox="0 0 24 24"
                stroke="currentColor"
                fill="none"
                strokeWidth="2"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <circle cx="12" cy="12" r="10" />
                <path d="m16 8-2.5 5.5L8 16l2.5-5.5Z" />
              </svg>
            )}
            <span className={styles.label}>
              <span>{name}</span>
              <span className={styles.subtitle}>
                {desktopText(locale, role === 'boss' ? 'boss.group' : 'counsel.subtitle')}
              </span>
            </span>
            {task && <TaskStatus status={task.status} unread={unread(task)} />}
          </ChatButton>
        )
      })}
    </div>
  )
}
