import { createContext, useContext, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { Dialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { PickerIcon } from './picker-icon'
import {
  workspaceOptions,
  workspaceKeys,
  workspaceHold,
  stepWorkspace,
  openWorkspaceOptions,
  type WorkspaceCursor,
} from './workspace-keyboard'
import styles from './workspace-keyboard-picker.style'

export type WorkspaceCommand = { hint?: string; open(): void }
export const WorkspaceCommandHost = createContext<RefObject<WorkspaceCommand | null> | null>(null)
const Row = createButton(() => styles.row)

export function WorkspaceKeyboardPicker({
  workspace,
  git,
  blocked,
  choose,
}: {
  workspace: AgentSession['workspace']
  git: boolean
  blocked: boolean
  choose: (choice: 'local' | 'planned') => void
}) {
  const locale = useContext(DesktopLanguage)
  const host = useContext(WorkspaceCommandHost)
  const latest = useRef({ choose, workspace, locale, git })
  useLayoutEffect(() => {
    latest.current = { choose, workspace, locale, git }
  }, [choose, workspace, locale, git])
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const [cursor, setCursor] = useState<WorkspaceCursor | null>(null)
  // A release can reach the document before React has mounted the dialog.
  const current = useRef<WorkspaceCursor | null>(null)
  function show(next: WorkspaceCursor | null) {
    current.current = next
    setCursor(next)
  }
  function finish(index?: number) {
    const selected = index === undefined ? undefined : current.current?.rows[index]
    show(null)
    if (
      !blocked &&
      selected &&
      !selected.selected &&
      selected.kind !== 'current' &&
      (latest.current.git || selected.kind === 'local')
    )
      latest.current.choose(selected.kind)
  }
  useLayoutEffect(() => {
    const profile = workspaceKeys(desktopShortcutProfile())
    function options() {
      const { locale, workspace, git } = latest.current
      return workspaceOptions(locale, workspace, git)
    }
    const command = {
      hint: profile.hint,
      open: () => show(openWorkspaceOptions(options(), false)),
    }
    if (host) host.current = command
    if (blocked) {
      profile.reset()
      if (current.current) show(null)
    }
    function down(raw: Event) {
      const e = raw as KeyboardEvent
      const active = current.current
      if (blocked || e.defaultPrevented || e.isComposing) {
        profile.reset()
        return
      }
      const match = profile.match(e)
      if (!active && !match) return
      if (
        !active &&
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      ) {
        profile.reset()
        return
      }
      if (!match && !['ArrowDown', 'ArrowUp', 'Escape', 'Enter'].includes(e.key)) return
      e.preventDefault()
      e.stopImmediatePropagation()
      if (match === 'prefix') return
      if (match === 'toggle') {
        const armed = workspaceHold(e)
        show(
          active ? stepWorkspace({ ...active, armed }, 1) : openWorkspaceOptions(options(), armed),
        )
      } else if (active) {
        if (e.key === 'Escape') finish()
        else if (e.key === 'Enter') finish(active.index)
        else show(stepWorkspace(active, e.key === 'ArrowDown' ? 1 : -1))
      }
    }
    function up(raw: Event) {
      const active = current.current
      if (active?.armed && !workspaceHold(raw as KeyboardEvent)) {
        raw.preventDefault()
        raw.stopImmediatePropagation()
        finish(active.index)
      }
    }
    function blur() {
      profile.reset()
      show(null)
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
      if (host?.current === command) host.current = null
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', blur)
    }
  }, [host, blocked])
  useLayoutEffect(() => {
    if (cursor) buttons.current[cursor.index]?.focus()
  }, [cursor])
  return (
    <Dialog.Root
      open={!!cursor}
      onOpenChange={(open) => {
        if (!open) finish()
      }}
    >
      <Dialog.Viewport>
        <Dialog.Backdrop />
        <Dialog.Popup className={styles.card}>
          <Dialog.Title className={styles.title}>
            {desktopText(locale, 'keyboard_options.choose_workspace')}
          </Dialog.Title>
          {cursor?.rows.map((row, index) => (
            <Row
              type="button"
              key={row.kind}
              ref={(node) => {
                buttons.current[index] = node
              }}
              tabIndex={cursor.index === index ? 0 : -1}
              autoFocus={cursor.index === index}
              aria-pressed={row.selected}
              data-active={cursor.index === index}
              onFocus={() => {
                const live = current.current
                if (live && live.index !== index) show({ ...live, index })
              }}
              onClick={() => finish(index)}
            >
              <PickerIcon icon={row.kind === 'local' ? 'local' : 'fork'} size={14} />
              <span className={styles.label}>{row.label}</span>
              {row.selected && <PickerIcon icon="check" size={12} />}
            </Row>
          ))}
          <Dialog.Description className={styles.hint}>
            {desktopText(locale, 'keyboard_options.keyboard_hint')}
          </Dialog.Description>
        </Dialog.Popup>
      </Dialog.Viewport>
    </Dialog.Root>
  )
}
