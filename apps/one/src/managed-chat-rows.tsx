import { SidebarShortcutTag } from './sidebar-shortcut-tags'
import type { BossTransport } from './boss-speech-playback'
import { MarkerIcon } from './status-markers'
import transcript from './transcript-view.style'
import { ContextMenu, Tooltip } from 'one/ui'
import menuStyles from './desktop-home.style'
import { snapshot, subscribe } from 'onyxia/valtio'
import { hasUnseenReply } from './unseen-replies'
import type { RemoteChatHost } from './remote-managed-chats'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { rosterSections, type EmployeeGroup, type MemberRow } from './employee-sidebar'
import { commandIcons } from './command-icons'
import { employeeJobIcon } from './boss-goals'
import { useSidebarModel } from './task-row'
import { SidebarGroupHeading, SidebarOptionGroup, useSidebarOption } from './sidebar-option'
import { ProviderMark } from './provider-mark'
import { appearanceIcons } from './appearance-icons'
import type { ProjectName } from './project-display-names'
import type { WakuClient, CustomCommandIcon, BossEmployee } from '@waku/client'
import { Fragment, useContext, useState, useSyncExternalStore, type ReactNode } from 'react'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession } from '@waku/client'
import type { ChatRole, ChatRow } from './managed-chats'
import { DesktopLanguage, desktopText } from './desktop-language'
import { SenderAvatar } from './message-source'
import { TaskStatus } from './task-status'
import styles from './managed-chat-rows.style'

const ChatButton = createButton(() => styles.row)

type RosterProps = {
  archiveRow(row: MemberRow, host?: RemoteChatHost): void
  archiveBusy: boolean
  client: WakuClient | null
  personaIcons?: Map<string, CustomCommandIcon>
  projectName: ProjectName
  grouped: boolean
  folds: ReadonlySet<string>
  heading(group: EmployeeGroup, label: string): ReactNode
  visit(id: string, host?: RemoteChatHost): void
  unread(task: AgentSession): boolean
}

type Props = RosterProps & {
  transport: BossTransport<WakuClient> | null
  members: MemberRow[]
  remoteMembers: ReadonlyMap<string, { rows: MemberRow[] }>
  rows: readonly ChatRow[]
  sessions: readonly AgentSession[]
  selected?: string | null
  open: (role: ChatRole, host?: RemoteChatHost) => void
  hosts: readonly RemoteChatHost[]
  remoteSelected: string | null
  workspace: RemoteWorkspace | null
}

export function ManagedChatRows({
  transport,
  client,
  personaIcons,
  projectName,
  members,
  remoteMembers,
  grouped,
  folds,
  heading,
  archiveRow,
  archiveBusy,
  visit,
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
  const roster = {
    archiveRow,
    archiveBusy,
    client,
    personaIcons,
    projectName,
    grouped,
    folds,
    heading,
    visit,
    unread,
  }
  return (
    <div className={styles.group}>
      {(['boss', 'counsel'] as const).map((role) => {
        const row = rows.find((row) => row.role === role)
        const task = row?.sessionId ? sessions.find((task) => task.id === row.sessionId) : undefined
        return (
          <Fragment key={role}>
            {row && (
              <Chat
                transport={role === 'boss' && transport?.host === client ? transport : null}
                row={row}
                task={task}
                selected={!!row.sessionId && row.sessionId === selected}
                unread={!!task && unread(task)}
                open={() => open(role)}
              />
            )}
            {row && role === 'boss' && <Roster {...roster} members={members} selected={selected} />}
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
                  <Fragment key={host.hostId}>
                    <Chat
                      transport={
                        role === 'boss' && transport?.host === host.client ? transport : null
                      }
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
                    {role === 'boss' && (
                      <Roster
                        {...roster}
                        host={host}
                        members={remoteMembers.get(host.hostId)?.rows ?? []}
                        replies={workspace.catalogs.repliesFor(host.identity)}
                        selected={remoteSelected}
                      />
                    )}
                  </Fragment>
                )
              })}
          </Fragment>
        )
      })}
    </div>
  )
}

function Faces({ rows }: { rows: MemberRow[] }) {
  const locale = useContext(DesktopLanguage)
  const faces = rows.filter((row) => row.employee).slice(0, 4)
  return (
    <span className={styles.faces}>
      {faces.map((row) => (
        <span key={row.id} data-expired={row.expired}>
          <ManagedChatAvatar identity={row.employee!.identity} />
        </span>
      ))}
      {rows.length > faces.length &&
        desktopText(locale, 'sidebar.collapsed_group_members', {
          count: rows.length - faces.length,
        })}
    </span>
  )
}

function ModelDetail({ task, client }: { task: AgentSession; client: WakuClient | null }) {
  const model = useSidebarModel(task, true, client)
  return (
    model && (
      <span className={styles.subtitle}>
        <ProviderMark name={model.icon} size={12} /> {model.label}
      </span>
    )
  )
}

function EmployeeDetail({
  employee,
  task,
  client,
  icons,
}: {
  employee: BossEmployee
  task?: AgentSession
  client: WakuClient | null
  icons?: Map<string, CustomCommandIcon>
}) {
  const locale = useContext(DesktopLanguage)
  const option = useSidebarOption()
  if (option && task) return <ModelDetail task={task} client={client} />
  const job = employee.workspaceTransition
    ? desktopText(locale, 'boss.status_switching_workspace')
    : employee.jobTitle
  return (
    <span className={styles.subtitle}>
      {commandIcons[employeeJobIcon(job, employee, icons)](12)} {job}
    </span>
  )
}

function Roster({
  client,
  personaIcons,
  projectName,
  members,
  grouped,
  folds,
  heading,
  archiveRow,
  archiveBusy,
  visit,
  unread,
  selected,
  host,
  replies,
}: RosterProps & {
  members: MemberRow[]
  selected?: string | null
  host?: RemoteChatHost
  replies?: ReturnType<RemoteWorkspace['catalogs']['repliesFor']>
}) {
  const locale = useContext(DesktopLanguage)
  const [hovered, setHovered] = useState<string>()
  const [focusedAction, setFocusedAction] = useState<string>()
  const [reveals, setReveals] = useState<Partial<Record<EmployeeGroup, number>>>({})
  const labels = {
    planning: desktopText(locale, 'phase.planning'),
    outcomes: 'Building',
    errands: 'Helping',
    waiting: 'Waiting',
    employees: 'Employees',
  }
  const watermarks = useSyncExternalStore(
    (change) => (replies ? subscribe(replies, change) : () => {}),
    () => replies && snapshot(replies).watermarks,
  )
  function unseen(task: AgentSession) {
    return watermarks ? hasUnseenReply(task, watermarks) : unread(task)
  }
  return rosterSections(members, grouped, folds, reveals).map(
    ({ group, visible, hidden, folded }) => {
      const more = desktopText(locale, 'sidebar.show_more')
      const hasUnread = folded && hidden.some((row) => row.task && unseen(row.task))
      const working = folded && hidden.find((row) => row.task?.status === 'working')
      const content = (
        <>
          {group && (
            <SidebarGroupHeading className={styles.heading}>
              {heading(group, labels[group])}
              {(hasUnread || working) && (
                <TaskStatus status={hasUnread ? 'idle' : 'working'} unread={hasUnread} />
              )}
            </SidebarGroupHeading>
          )}
          {folded && group !== 'planning' && <Faces rows={hidden} />}
          {visible.map((row) => {
            const { id, employee, task } = row
            const archivable = employee ? employee.expired || employee.state === 'queued' : !!task
            const showAction = archivable && (hovered === id || focusedAction === id)
            const name = employee?.identity.name ?? task?.planning?.idea ?? labels.planning
            const project = task && projectName(task.project_id, host?.hostId)
            const chat = project === desktopText(locale, 'project.no_project_name')
            const projectLabel = chat
              ? desktopText(locale, 'project.chat')
              : (project ?? desktopText(locale, 'sidebar.unknown_project'))
            const key = host ? JSON.stringify([host.hostId, id]) : id
            const active = selected === key
            const member = (
              <div
                key={id}
                className={styles.member}
                onPointerEnter={() => setHovered(id)}
                onPointerLeave={() => setHovered(undefined)}
              >
                <ChatButton
                  data-member={employee ? 'employee' : 'planning'}
                  type="button"
                  aria-current={active ? 'true' : undefined}
                  onClick={() => visit(id, host)}
                >
                  {employee && <ManagedChatAvatar identity={employee.identity} />}
                  <span className={styles.label}>
                    <span>
                      {name}
                      {employee && <span className={styles.project}>{projectLabel}</span>}
                    </span>
                    {employee ? (
                      <EmployeeDetail
                        employee={employee}
                        task={task}
                        client={host?.client ?? client}
                        icons={host ? host.chats.state.goals?.personaIcons : personaIcons}
                      />
                    ) : (
                      <span className={styles.subtitle}>
                        {chat ? appearanceIcons.employeeChat(12) : commandIcons.folder(12)}{' '}
                        {projectLabel}
                      </span>
                    )}
                  </span>
                  <span className={styles.status} data-hidden={showAction}>
                    {employee?.state === 'queued' ? (
                      <span aria-label={desktopText(locale, 'boss.goals_status_queued')}>
                        {appearanceIcons.hourglass(12)}
                      </span>
                    ) : (
                      task && <TaskStatus status={task.status} unread={unseen(task)} />
                    )}
                  </span>
                  {!employee && <SidebarShortcutTag planning id={key} />}
                </ChatButton>
                {archivable && (
                  <button
                    type="button"
                    className={styles.archive}
                    data-visible={showAction}
                    onFocus={() => setFocusedAction(id)}
                    onBlur={() => setFocusedAction(undefined)}
                    aria-label={desktopText(locale, 'session.archive') + ' ' + name}
                    disabled={archiveBusy}
                    onClick={() => archiveRow(row, host)}
                  >
                    {commandIcons.archive(12)}
                  </button>
                )}
              </div>
            )
            if (employee || !task) return member
            return (
              <ContextMenu.Root key={id}>
                <ContextMenu.Trigger>{member}</ContextMenu.Trigger>
                <ContextMenu.Popup className={menuStyles.taskMenu}>
                  <ContextMenu.Item
                    className={menuStyles.taskMenuItem}
                    onClick={() => archiveRow(row, host)}
                  >
                    {commandIcons.archive(14)}
                    {desktopText(locale, 'session.archive')}
                  </ContextMenu.Item>
                </ContextMenu.Popup>
              </ContextMenu.Root>
            )
          })}
          {group && !folded && hidden.length > 0 && (
            <button
              type="button"
              className={styles.more}
              aria-label={more}
              onClick={() =>
                setReveals((previous) => ({ ...previous, [group]: (previous[group] ?? 0) + 30 }))
              }
            >
              <Faces rows={hidden} />
            </button>
          )}
        </>
      )
      return group ? (
        <SidebarOptionGroup key={group} id={group} scope={host?.identity ?? client}>
          {content}
        </SidebarOptionGroup>
      ) : (
        <Fragment key="flat">{content}</Fragment>
      )
    },
  )
}

function Chat({
  transport,
  row,
  task,
  hostName,
  selected,
  unread,
  replies,
  open,
}: {
  transport: BossTransport<WakuClient> | null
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
  const button = (
    <ChatButton
      type="button"
      aria-label={hostName ? name + ' · ' + hostName : name}
      aria-current={selected ? 'true' : undefined}
      onClick={open}
    >
      <ManagedChatAvatar identity={identity} />
      <span className={styles.label} data-voice={transport ? true : undefined}>
        <span>{name}</span>
        <span className={styles.subtitle}>
          {desktopText(locale, role === 'boss' ? 'boss.group' : 'counsel.subtitle')}
          {hostName && ' · ' + hostName}
        </span>
      </span>
      {task && <TaskStatus status={task.status} unread={unread ?? remoteUnread} />}
    </ChatButton>
  )
  if (!transport) return button
  const label = desktopText(locale, `boss.${transport.action}_voice`)
  return (
    <div className={styles.member}>
      {button}
      <Tooltip.Root>
        <Tooltip.Trigger className={styles.voice} aria-label={label} onClick={transport.toggle}>
          {transport.action === 'pause' ? (
            appearanceIcons.pauseAudio(13)
          ) : transport.action === 'resume' ? (
            appearanceIcons.run(13)
          ) : (
            <MarkerIcon icon="rotate-cw" size={13} />
          )}
        </Tooltip.Trigger>
        <Tooltip.Popup className={transcript.tooltip} side="bottom" sideOffset={6}>
          {label}
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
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
