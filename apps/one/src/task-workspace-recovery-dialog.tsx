import { useContext, useEffect, useRef, useState } from 'react'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { TaskToast } from './task-toast'
import { existingWorktreeName, listExistingWorktrees } from './workspace-picker'
import {
  RecoveryNoticeError,
  repairTaskWorkspace,
  watchTaskRecovery,
} from './task-workspace-recovery'
import styles from './base-push-dialog.style'
import recovery from './task-workspace-recovery-dialog.style'
import commit from './git-commit-dialog.style'

const Action = createButton(styles.action)

export function TaskWorkspaceRecovery({
  client,
  task,
  project,
  current,
  refresh,
  notify,
}: {
  client: WakuClient
  task: AgentSession
  project: string
  current(): boolean
  refresh(): void
  notify(message: string): void
}) {
  const locale = useContext(DesktopLanguage)
  const [notice, setNotice] = useState('')
  const [open, setOpen] = useState(false)
  const [paths, setPaths] = useState<string[]>([])
  const [start, setStart] = useState(0)
  const [pending, setPending] = useState(false)
  const locked = useRef(false)
  const cancel = useRef<HTMLButtonElement>(null)
  const visit = useRef(0)
  useEffect(() => {
    setOpen(false)
    setNotice('')
    const stop = watchTaskRecovery(client, (event) => {
      if (event.id !== task.id || !current()) return
      event.handled = true
      if (event.required) setNotice(desktopText(locale, 'session.workspace_recovery_needed'))
      else {
        setNotice('')
        if (event.recreated) notify(desktopText(locale, 'session.worktree_recreated'))
        refresh()
      }
    })
    return () => {
      stop()
      visit.current++
    }
  }, [client, task.id, locale])
  useEffect(() => {
    if (open && !pending) cancel.current?.focus()
  }, [open, pending, start])
  function dismiss() {
    if (locked.current) return
    setOpen(false)
    setNotice('')
  }
  async function choose(action: 'locate' | 'restore' | 'existing', path?: string) {
    if (locked.current || !current()) return
    const version = visit.current
    const valid = () => version === visit.current && current()
    locked.current = true
    setPending(true)
    try {
      if (action === 'locate') {
        const rows = await listExistingWorktrees(client, project)
        if (!valid()) return
        const entries = rows.map((row) => row.path).filter(Boolean)
        if (!entries.length) {
          setOpen(false)
          setNotice(desktopText(locale, 'session.workspace_recovery_needed'))
          return
        }
        setPaths(entries)
        setStart(0)
        return
      }
      if (action === 'existing' && !path) return
      await repairTaskWorkspace(
        client,
        task,
        project,
        path ? { path, restore: false } : { path: null, restore: true },
        valid,
      )
      if (!valid()) return
      setOpen(false)
      notify(desktopText(locale, 'session.workspace_recovered'))
    } catch (cause) {
      if (!valid()) return
      setOpen(false)
      if (cause instanceof RecoveryNoticeError) return notify(cause.message)
      setNotice(
        desktopText(locale, 'session.workspace_recovery_failed', {
          error: cause instanceof Error ? cause.message : String(cause),
        }),
      )
    } finally {
      locked.current = false
      setPending(false)
    }
  }
  if (!open)
    return notice ? (
      <TaskToast
        message={notice}
        error
        onDismiss={dismiss}
        action={{
          label: desktopText(locale, 'session.recover_workspace'),
          run: () => {
            setPaths([])
            setOpen(true)
          },
        }}
      />
    ) : null
  const page = paths.slice(start, start + 3)
  return (
    <AlertDialog.Root
      open
      onOpenChange={(value) => {
        if (!value) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={commit.scrim} onClick={dismiss} />
        <AlertDialog.Popup className={styles.card} aria-busy={pending}>
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>
              {desktopText(
                locale,
                page.length ? 'session.locate_worktree' : 'session.recover_workspace',
              )}
            </AlertDialog.Title>
            <AlertDialog.Description className={page.length ? recovery.paths : styles.description}>
              {page.length
                ? page.join('\n')
                : desktopText(locale, 'session.workspace_recovery_detail')}
            </AlertDialog.Description>
          </div>
          <div className={styles.actions}>
            <Action ref={cancel} type="button" disabled={pending} onClick={dismiss}>
              {desktopText(locale, 'common.cancel')}
            </Action>
            {page.length ? (
              page.map((path) => (
                <Action
                  type="button"
                  key={path}
                  disabled={pending}
                  aria-label={path}
                  onClick={() => void choose('existing', path)}
                >
                  {existingWorktreeName(path)}
                </Action>
              ))
            ) : (
              <>
                <Action type="button" disabled={pending} onClick={() => void choose('locate')}>
                  {desktopText(locale, 'session.locate_worktree')}
                </Action>
                <Action type="button" disabled={pending} onClick={() => void choose('restore')}>
                  {desktopText(locale, 'session.restore_task_workspace')}
                </Action>
              </>
            )}
            {paths.length > 3 && (
              <Action
                type="button"
                disabled={pending}
                onClick={() => setStart(start + 3 >= paths.length ? 0 : start + 3)}
              >
                {desktopText(locale, 'session.more_recovery_worktrees')}
              </Action>
            )}
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
