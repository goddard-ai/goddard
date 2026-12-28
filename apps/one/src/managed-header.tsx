import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { Input, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import {
  retryPlanDelivery,
  changeManagedIdentity,
  type ManagedMember,
  type IdentityChange,
} from './managed-identity'
import { EmployeeAssignmentMenu } from './employee-assignment-menu'
import { SenderAvatar } from './message-source'
import styles from './managed-header.style'
import toolbar from './git-panel-toggle.style'

const Retry = createButton(() => styles.retry)
const Face = createButton(() => styles.face)
const Name = createButton(() => styles.name)

export function ManagedHeader({
  member,
  client,
  current,
  refresh,
  openPlan,
  notify,
  report,
}: {
  member: ManagedMember
  client: WakuClient
  current: () => boolean
  refresh: () => void
  openPlan: (id: string) => void
  notify: (message: string) => void
  report: (error: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const rename = desktopText(locale, 'common.rename')
  const face = desktopText(locale, 'boss.new_face')
  const { identity, role } = member
  const job =
    role === 'employee'
      ? member.jobTitle
      : desktopText(locale, role === 'boss' ? 'boss.group' : 'counsel.title')
  const [edit, setEdit] = useState<string | null>(null)
  const [queued, setQueued] = useState<string>()
  const [pending, setPending] = useState(false)
  const submitting = useRef(false)
  const editing = useRef(false)
  const mounted = useRef(false)
  useLayoutEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const active = () => mounted.current && current()
  async function apply(change: IdentityChange | { type: 'retry' }) {
    if (!active() || submitting.current) return
    submitting.current = true
    setPending(true)
    try {
      if (change.type === 'retry') {
        if (await retryPlanDelivery(client, member, active)) {
          setQueued(member.blockedAttempt)
          notify(desktopText(locale, 'boss.resume_queued'))
        }
      } else await changeManagedIdentity(client, member, change, active)
    } catch (error) {
      if (active()) report(error instanceof Error ? error.message : String(error))
    } finally {
      submitting.current = false
      if (mounted.current) setPending(false)
      refresh()
    }
  }
  function begin() {
    if (submitting.current || !active()) return
    editing.current = true
    setEdit(identity.name)
  }
  function finish(cancel = false) {
    if (!editing.current) return
    editing.current = false
    setEdit(null)
    if (!cancel && edit !== null) void apply({ type: 'rename', name: edit })
  }
  function regenerate() {
    void apply({ type: 'regenerateAvatar' })
  }
  return (
    <div className={styles.identity}>
      <Tooltip.Root>
        <Tooltip.Trigger
          render={
            <Face
              type="button"
              aria-label={face}
              aria-disabled={pending}
              onDoubleClick={(event) => {
                event.stopPropagation()
                regenerate()
              }}
              onClick={(event) => {
                if (event.detail === 0) regenerate()
              }}
            />
          }
        >
          <SenderAvatar
            key={identity.avatarStyle + ':' + identity.avatarSeed}
            identity={identity}
            sidebar
          />
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">
          {face}
        </Tooltip.Popup>
      </Tooltip.Root>
      {edit !== null ? (
        <Input
          autoFocus
          className={styles.input}
          aria-label={rename}
          value={edit}
          onValueChange={setEdit}
          onFocus={(event) => (event.currentTarget as HTMLInputElement).select()}
          onBlur={() => finish()}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || !['Enter', 'Escape'].includes(event.key)) return
            event.preventDefault()
            event.stopPropagation()
            finish(event.key === 'Escape')
          }}
        />
      ) : (
        <Tooltip.Root>
          <Tooltip.Trigger
            render={
              <Name
                type="button"
                aria-label={rename + ' ' + identity.name}
                aria-disabled={pending}
                onDoubleClick={(event) => {
                  event.stopPropagation()
                  begin()
                }}
                onClick={(event) => {
                  if (event.detail === 0) begin()
                }}
                onKeyDown={(event) => {
                  if (event.key === ' ') event.preventDefault()
                }}
              />
            }
          >
            {identity.name}
          </Tooltip.Trigger>
          <Tooltip.Popup className={toolbar.tip} side="bottom">
            {rename}
          </Tooltip.Popup>
        </Tooltip.Root>
      )}
      <span className={styles.job}>{job}</span>
      {member.assignment && (
        <EmployeeAssignmentMenu
          assignment={member.assignment}
          openPlan={(id) => {
            if (active()) openPlan(id)
          }}
        />
      )}
      {member.blockedAttempt && queued !== member.blockedAttempt && (
        <Tooltip.Root>
          <Tooltip.Trigger
            render={
              <Retry
                type="button"
                disabled={pending}
                onClick={() => void apply({ type: 'retry' })}
              />
            }
          >
            {desktopText(locale, 'boss.plan_retry')}
          </Tooltip.Trigger>
          <Tooltip.Popup className={toolbar.tip} side="bottom">
            {desktopText(locale, 'boss.plan_retry_hint')}
          </Tooltip.Popup>
        </Tooltip.Root>
      )}
    </div>
  )
}
