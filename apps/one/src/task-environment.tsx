import { WorkSections, useWorkItems, workSummary } from './background-work-view'
import type { BackgroundWork, WorkItem } from './background-work'
import { One } from 'one'
import { Popover, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { commitStatus, gitOperationState, pendingGitOperation, watchGitOperation } from './git-operation'
import { taskIdentifiers, type TaskIdentifier } from './task-identifiers'
import type { TaskReviewRequest } from './workspace-review-data'
import toolbar from './git-panel-toggle.style'
import styles from './task-environment.style'

const Action = createButton(() => styles.action)
const Copy = createButton(() => styles.copy)

export async function copyIdentifier(value: string) {
  try {
    return !!(await One.Clipboard.setString(value))
  } catch {
    return false
  }
}

function IdentifierRow({ item }: { item: TaskIdentifier }) {
  const locale = useContext(DesktopLanguage)
  const [copied, setCopied] = useState(false)
  const [failed, setFailed] = useState(false)
  const generation = useRef(0)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  useEffect(
    () => () => {
      generation.current++
      clearTimeout(timer.current)
    },
    [],
  )
  const name = desktopText(locale, item.label)
  const label = copied
    ? desktopText(locale, 'common.copied')
    : desktopText(locale, 'common.copy_named', { name })
  async function copy() {
    const current = ++generation.current
    const success = await copyIdentifier(item.value)
    if (generation.current !== current) return
    clearTimeout(timer.current)
    setFailed(!success)
    setCopied(success)
    if (success) timer.current = setTimeout(() => setCopied(false), 2000)
  }
  return (
    <div>
      <div className={styles.label}>{name}</div>
      <div className={styles.field}>
        <span className={styles.value}>{item.value}</span>
        <Tooltip.Root>
          <Tooltip.Trigger render={<Copy type="button" aria-label={label} onClick={copy} />}>
            <GitActionIcon name={copied ? 'check' : 'copy'} size={12} />
          </Tooltip.Trigger>
          <Tooltip.Popup className={toolbar.tip} side="top">
            {label}
          </Tooltip.Popup>
        </Tooltip.Root>
      </div>
      {failed && <div role="alert">Could not copy to clipboard.</div>}
    </div>
  )
}

export function TaskEnvironment({
  task,
  work,
  onWork,
  git,
  onCommit,
  onReview,
}: {
  work?: BackgroundWork | null
  onWork(runtimeId: string, item: WorkItem): void
  task: Pick<AgentSession, 'id' | 'provider_cursor'>
  git?: { daemon: string; client: WakuClient; cwd: string; current(): boolean }
  onCommit(checkout: string, taskId: string): void
  onReview(request: TaskReviewRequest): void
}) {
  const [open, setOpen] = useState(false)
  const locale = useContext(DesktopLanguage)
  const items = useWorkItems(work, true)
  const summary = workSummary(items, locale)
  const label = summary || desktopText(locale, 'environment.summary')
  useEffect(() => {
    if (!work) return
    work.refresh()
    const timer = setInterval(work.refresh, 5000)
    return () => clearInterval(timer)
  }, [work])
  const checkout = git ? JSON.stringify([git.daemon, git.cwd]) : ''
  const pending = useSyncExternalStore(
    (listener) => watchGitOperation(checkout, listener),
    () => gitOperationState(checkout),
  )
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tooltip.Root>
        <Tooltip.Trigger render={<Popover.Trigger className={styles.trigger} aria-label={label} />}>
          <svg
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <circle cx="12" cy="12" r="10" />
            <path d="M12 16v-4m0-4h.01" />
          </svg>
          {summary && <span className={styles.dot} aria-hidden="true" />}
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">
          {label}
        </Tooltip.Popup>
      </Tooltip.Root>
      {open && (
        <Popover.Popup
          className={styles.panel}
          side="bottom"
          align="end"
          sideOffset={6}
          aria-label={label}
        >
          {git && (
            <>
              <div>
                <div className={styles.title}>{desktopText(locale, 'environment.title')}</div>
                <Action
                  type="button"
                  disabled={!!pending}
                  aria-busy={!!pending?.action}
                  onClick={() => {
                    if (!git.current() || !git.client.connected || pendingGitOperation(checkout))
                      return
                    setOpen(false)
                    onCommit(checkout, task.id)
                  }}
                >
                  <GitActionIcon name={pending ? 'loading' : 'commit'} size={14} />
                  {desktopText(locale, pending?.action ? commitStatus[pending.action] : 'environment.commit_or_push')}
                </Action>
                <Action
                  type="button"
                  onClick={() => {
                    if (!git.current() || !git.client.connected) return
                    setOpen(false)
                    onReview({
                      id: crypto.randomUUID(),
                      taskId: task.id,
                      source: 'branch',
                      client: git.client,
                      cwd: git.cwd,
                    })
                  }}
                >
                  <img className={styles.github} src="/github.svg" alt="" />
                  {desktopText(locale, 'environment.compare_branch')}
                  <svg
                    className={styles.arrow}
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M7 17 17 7M7 7h10v10" />
                  </svg>
                </Action>
              </div>
              <div className={styles.rule} />
            </>
          )}
          {work && items.length > 0 && (
            <>
              <WorkSections
                work={work}
                items={items}
                open={(item) => {
                  setOpen(false)
                  onWork(work.runtimeId, item)
                }}
              />
              <div className={styles.rule} />
            </>
          )}
          <div className={styles.identifiers}>
            {taskIdentifiers(task).map((item) => (
              <IdentifierRow key={item.id + ':' + item.value} item={item} />
            ))}
          </div>
        </Popover.Popup>
      )}
    </Popover.Root>
  )
}
