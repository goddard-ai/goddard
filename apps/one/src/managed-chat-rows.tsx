import { subscribe } from 'onyxia/valtio'
import { hasUnseenReply } from './unseen-replies'
import type { RemoteChatHost } from './remote-managed-chats'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { Fragment, useContext, useSyncExternalStore } from 'react'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession } from '@waku/client'
import type { ChatRole, ChatRow } from './managed-chats'
import { DesktopLanguage, desktopText } from './desktop-language'
import { SenderAvatar } from './message-source'
import { TaskStatus } from './task-status'
import styles from './managed-chat-rows.style'

const ChatButton = createButton(() => styles.row)

type Props = {
  rows: readonly ChatRow[]
  sessions: readonly AgentSession[]
  selected?: string | null
  unread: (task: AgentSession) => boolean
  open: (role: ChatRole, host?: RemoteChatHost) => void
  hosts: readonly RemoteChatHost[]
  remoteSelected: string | null
  workspace: RemoteWorkspace | null
}

export function ManagedChatRows({
  rows,
  sessions,
  selected,
  unread,
  open,
  hosts,
  remoteSelected,
  workspace,
}: Props) {
  if (!rows.length && !hosts.length) return null
  return (
    <div className={styles.group}>
      {(['boss', 'counsel'] as const).map((role) => {
        const row = rows.find((row) => row.role === role)
        const task = row?.sessionId ? sessions.find((task) => task.id === row.sessionId) : undefined
        return (
          <Fragment key={role}>
            {row && (
              <Chat
                row={row}
                task={task}
                selected={!!row.sessionId && row.sessionId === selected}
                unread={!!task && unread(task)}
                open={() => open(role)}
              />
            )}
            {workspace &&
              hosts.map((host) => {
                const remote = host.rows.find((item) => item.role === role)
                if (!remote) return null
                const catalog = workspace.remotes.state.hosts[host.hostId]?.catalog
                const task =
                  remote.sessionId && catalog && 'type' in catalog
                    ? (catalog.sessions.find((item) => item.id === remote.sessionId) as
                        AgentSession | undefined)
                    : undefined
                return (
                  <Chat
                    key={host.hostId}
                    row={remote}
                    task={task}
                    hostName={host.name}
                    replies={workspace.catalogs.repliesFor(host.identity)}
                    selected={
                      !!remote.sessionId &&
                      remoteSelected === JSON.stringify([host.hostId, remote.sessionId])
                    }
                    open={() => open(role, host)}
                  />
                )
              })}
          </Fragment>
        )
      })}
    </div>
  )
}

function Chat({
  row,
  task,
  hostName,
  selected,
  unread,
  replies,
  open,
}: {
  row: ChatRow
  task?: AgentSession
  hostName?: string
  selected: boolean
  unread?: boolean
  replies?: ReturnType<RemoteWorkspace['catalogs']['repliesFor']>
  open: () => void
}) {
  const remoteUnread = useSyncExternalStore(
    (change) => (replies ? subscribe(replies, change) : () => {}),
    () => !!replies && !!task && hasUnseenReply(task, replies.watermarks),
  )
  const locale = useContext(DesktopLanguage)
  const { identity, role } = row
  const name = identity?.name ?? desktopText(locale, 'counsel.title')
  return (
    <ChatButton
      type="button"
      aria-label={hostName ? name + ' · ' + hostName : name}
      aria-current={selected ? 'true' : undefined}
      onClick={open}
    >
      <ManagedChatAvatar identity={identity} />
      <span className={styles.label}>
        <span>{name}</span>
        <span className={styles.subtitle}>
          {desktopText(locale, role === 'boss' ? 'boss.group' : 'counsel.subtitle')}
          {hostName && ' · ' + hostName}
        </span>
      </span>
      {task && <TaskStatus status={task.status} unread={unread ?? remoteUnread} />}
    </ChatButton>
  )
}

export function ManagedChatAvatar({
  identity,
  intro = false,
}: {
  identity: ChatRow['identity']
  intro?: boolean
}) {
  return identity ? (
    <SenderAvatar
      key={identity.avatarSeed + ':' + identity.avatarStyle}
      identity={identity}
      sidebar={!intro}
      intro={intro}
    />
  ) : (
    <svg
      width={intro ? 28 : 24}
      height={intro ? 28 : 24}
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
  )
}
