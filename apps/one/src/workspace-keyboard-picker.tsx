import { pickerHandoff } from './terminal-picker'
import { keyboardOptions } from './keyboard-options'
import { usePickerFavorite } from './picker-favorite'
import type { TerminalAccess } from './terminal-shortcuts'
import { useDesktopMenuCommand } from './desktop-menu-command'
import {
  Fragment,
  createContext,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react'
import { Dialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import type { AgentSession } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { ProviderMark } from './provider-mark'
import { accessMarks, zapMark } from './provider-marks'
import { providers } from './sidebar-model-detail'
import { PickerIcon } from './picker-icon'
import {
  effortKeys,
  workspaceOptions,
  workspaceKeys,
  workspaceHold,
  stepAccess,
  stepChoice,
  openChoices,
  type ChoiceCursor,
} from './workspace-keyboard'
import styles from './workspace-keyboard-picker.style'

export type AccessCommand = (action: TerminalAccess, pane: string) => void
export const AccessCommandHost = createContext<RefObject<AccessCommand | null> | null>(null)
export type WorkspaceCommand = {
  hint?: string
  open(): void
  terminal: ReturnType<typeof pickerHandoff>
}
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
  return (
    <KeyboardChoicePicker
      mode="workspace"
      host={host}
      blocked={blocked}
      rows={workspaceOptions(locale, workspace, git)}
      choose={(row) => {
        if (row.kind === 'local' || (git && row.kind === 'planned')) choose(row.kind)
      }}
    />
  )
}

function ChoiceMenuCommand({
  mode,
  enabled,
  open,
  toggle,
}: {
  mode: 'workspace' | 'access'
  enabled: boolean
  open: boolean
  toggle: () => void
}) {
  useDesktopMenuCommand(
    mode === 'workspace' ? 'workspacePicker' : 'modePicker',
    enabled,
    toggle,
    open,
  )
  return null
}

export function KeyboardChoicePicker({
  mode,
  host,
  rows,
  blocked,
  disabled,
  choose,
  terminalFocused,
}: {
  mode: 'effort' | 'workspace' | 'favorites' | 'access'
  host?: RefObject<WorkspaceCommand | null> | null
  rows: ChoiceCursor['rows']
  blocked: boolean
  disabled?: boolean
  choose: (row: ChoiceCursor['rows'][number]) => void
  terminalFocused?: () => boolean
}) {
  const locale = useContext(DesktopLanguage)
  const accessHost = useContext(AccessCommandHost)
  const terminalPane = useRef<string | null>(null)
  const latest = useRef({ choose, rows, disabled, terminalFocused })
  useLayoutEffect(() => {
    latest.current = { choose, rows, disabled, terminalFocused }
  })
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const [cursor, setCursor] = useState<ChoiceCursor | null>(null)
  const favoriteKey = usePickerFavorite(!!cursor && !blocked)
  // A release can reach the document before React has mounted the dialog.
  const current = useRef<ChoiceCursor | null>(null)
  const menuRef = useRef<ReturnType<typeof keyboardOptions> | null>(null)
  function show(next: ChoiceCursor | null) {
    if (!next) menuRef.current?.reset()
    if (!next?.armed) terminalPane.current = null
    current.current = next
    setCursor(next)
  }
  function highlight(index: number) {
    const live = current.current
    if (live && live.index !== index) show({ ...live, index })
  }
  function finish(index?: number) {
    const selected = index === undefined ? undefined : current.current?.rows[index]
    if (selected?.kind === 'environment' && selected.disabled) return
    if (selected && latest.current.disabled && mode !== 'access') return
    show(null)
    if (
      !blocked &&
      !latest.current.disabled &&
      selected &&
      (!selected.selected || mode === 'access')
    )
      latest.current.choose(selected)
  }
  const environmentEnabled = rows.some((row) => row.kind === 'environment')
  useLayoutEffect(() => {
    const menu = keyboardOptions(desktopShortcutProfile())
    menuRef.current = menu
    const profile =
      mode !== 'workspace'
        ? effortKeys(desktopShortcutProfile(), mode, environmentEnabled)
        : workspaceKeys(desktopShortcutProfile())
    const held = (event: KeyboardEvent) =>
      mode === 'favorites'
        ? event.altKey
        : mode !== 'workspace'
          ? event.metaKey
          : workspaceHold(event)
    const command = {
      hint: profile.hint,
      open: () => show(openChoices(latest.current.rows, false)),
      terminal: pickerHandoff(
        () => current.current,
        (step) => {
          const active = current.current
          if (blocked || latest.current.disabled) return
          if (!active) return show(openChoices(latest.current.rows, step === 'cycle'))
          if (!active.armed) return
          if (step === 'cancel') finish()
          else if (step === 'release' || step === 'confirm') finish(active.index)
          else if (step !== 'open') show(stepChoice(active, step === 'up' ? -1 : 1))
        },
        () => !blocked && !document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'),
      ),
    }
    if (host) host.current = command
    if (blocked) {
      profile.reset()
      if (current.current) show(null)
    }
    function openAccess(held: boolean) {
      const rows = latest.current.rows
      const cursor = current.current ?? openChoices(rows, false)
      show(
        held && !latest.current.disabled
          ? stepAccess({ ...cursor, armed: true })
          : openChoices(rows, false),
      )
    }
    const terminalAccess: AccessCommand = (action, pane) => {
      const active = current.current
      if (blocked || (active && terminalPane.current !== pane)) return
      if (action === 'access-up' || action === 'access-down') {
        if (active?.armed) show(stepChoice(active, action === 'access-up' ? -1 : 1))
        return
      }
      if (action === 'access-release' || action === 'access-cancel') {
        if (active?.armed && terminalPane.current === pane)
          finish(action === 'access-release' ? active.index : undefined)
        return
      }
      if (
        !active &&
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      )
        return
      if (action === 'environment-open' && !environmentEnabled) {
        if (active?.armed) finish()
        return
      }
      terminalPane.current = pane
      openAccess(action === 'access-cycle')
    }
    if (mode === 'access' && accessHost && !blocked) accessHost.current = terminalAccess
    function down(raw: Event) {
      const e = raw as KeyboardEvent
      const active = current.current
      if (blocked || latest.current.terminalFocused?.() || e.defaultPrevented || e.isComposing) {
        menu.reset()
        profile.reset()
        return
      }
      if (active && favoriteKey.current?.(e, () => show(null))) {
        menu.reset()
        profile.reset()
        return
      }
      const match = profile.match(e)
      if (match === 'environment' && !latest.current.rows.some((row) => row.kind === 'environment'))
        return
      if (!active && !match) return
      if (
        !active &&
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
        )
      ) {
        menu.reset()
        profile.reset()
        return
      }
      const action = !match && active ? menu.match(e, false) : null
      if (!match && !action) return
      if (match) menu.reset()
      e.preventDefault()
      e.stopImmediatePropagation()
      if (match === 'prefix') return
      if (match === 'environment') {
        show(openChoices(latest.current.rows, false))
        return
      }
      if (match) {
        const armed = held(e) && !(mode === 'access' && latest.current.disabled)
        if (mode === 'access' && armed) {
          openAccess(true)
          return
        }
        const direction = match === 'backward' ? -1 : 1
        show(
          active
            ? stepChoice({ ...active, armed }, direction)
            : openChoices(latest.current.rows, armed, direction),
        )
      } else if (active) {
        if (action === 'dismiss') finish()
        else if (action === 'confirm') finish(active.index)
        else if (action === 'next' || action === 'previous') show(stepChoice(active, action === 'next' ? 1 : -1))
      }
    }
    function up(raw: Event) {
      const active = current.current
      if (active?.armed && !held(raw as KeyboardEvent)) {
        raw.preventDefault()
        raw.stopImmediatePropagation()
        finish(active.index)
      }
    }
    function blur() {
      menu.reset()
      profile.reset()
      show(null)
    }
    document.addEventListener('keydown', down, true)
    document.addEventListener('keyup', up, true)
    window.addEventListener('blur', blur)
    return () => {
      if (host?.current === command) host.current = null
      if (accessHost?.current === terminalAccess) accessHost.current = null
      document.removeEventListener('keydown', down, true)
      document.removeEventListener('keyup', up, true)
      window.removeEventListener('blur', blur)
    }
  }, [host, accessHost, blocked, mode, environmentEnabled])
  useLayoutEffect(() => {
    if (cursor) buttons.current[cursor.index]?.focus()
  }, [cursor])
  const dialog = (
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
            {desktopText(
              locale,
              mode === 'access'
                ? 'keyboard_options.choose_access_control'
                : mode === 'favorites'
                  ? 'keyboard_options.favorite_models'
                  : mode === 'effort'
                    ? 'keyboard_options.choose_reasoning_effort'
                    : 'keyboard_options.choose_workspace',
            )}
          </Dialog.Title>
          {mode === 'access' && (
            <div className={styles.title}>
              {desktopText(locale, 'keyboard_options.access_mode')}
            </div>
          )}
          <div className={styles.list}>
            {cursor?.rows.map((row, index) => (
              <Fragment
                key={
                  row.kind === 'favorite'
                    ? JSON.stringify(row.combo)
                    : row.kind === 'effort' || row.kind === 'access' || row.kind === 'environment'
                      ? (row.value ?? 'default-effort')
                      : row.kind
                }
              >
                {row.kind === 'environment' && cursor.rows[index - 1]?.kind !== 'environment' && (
                  <div className={styles.title}>{desktopText(locale, 'sandbox.environment')}</div>
                )}
                <Row
                  type="button"
                  data-favorite={row.kind === 'favorite'}
                  aria-disabled={disabled || (row.kind === 'environment' && row.disabled)}
                  ref={(node) => {
                    buttons.current[index] = node
                  }}
                  tabIndex={cursor.index === index ? 0 : -1}
                  autoFocus={cursor.index === index}
                  aria-pressed={row.selected}
                  data-active={cursor.index === index}
                  onFocus={() => highlight(index)}
                  onMouseMove={() => highlight(index)}
                  onClick={() => finish(index)}
                >
                  {row.kind === 'favorite' ? (
                    <>
                      <span className={styles.label}>
                        <span className={styles.name}>
                          <span className={styles.truncate}>{row.label}</span>
                          {row.detail && <span className={styles.trait}>{row.detail}</span>}
                          {row.combo.fast && (
                            <svg
                              role="img"
                              aria-label={desktopText(locale, 'keyboard_options.fast')}
                              width={11.5}
                              height={11.5}
                              viewBox={zapMark.viewBox}
                              fill="currentColor"
                            >
                              {zapMark.paths.map((path, i) => (
                                <path key={i} {...path} />
                              ))}
                            </svg>
                          )}
                        </span>
                        <span className={styles.provider}>
                          <ProviderMark name={providers[row.combo.provider].icon} size={12} />
                          {row.subtitle}
                        </span>
                      </span>
                      {row.hint && <span className={styles.hint}>{row.hint}</span>}
                    </>
                  ) : (
                    <>
                      {(row.kind === 'access' || row.kind === 'environment') && (
                        <AccessIcon icon={row.icon} size={14} />
                      )}
                      {row.kind !== 'access' &&
                        row.kind !== 'environment' &&
                        row.kind !== 'effort' && (
                          <PickerIcon icon={row.kind === 'local' ? 'local' : 'fork'} size={14} />
                        )}
                      <span className={styles.label}>
                        {row.label}
                        {(row.kind === 'effort' ||
                          row.kind === 'access' ||
                          row.kind === 'environment') &&
                          row.description && (
                            <span className={styles.description}>{row.description}</span>
                          )}
                      </span>
                      {row.selected && <PickerIcon icon="check" size={12} />}
                    </>
                  )}
                </Row>
              </Fragment>
            ))}
          </div>
          <Dialog.Description className={styles.hint}>
            {desktopText(locale, 'keyboard_options.keyboard_hint')}
          </Dialog.Description>
        </Dialog.Popup>
      </Dialog.Viewport>
    </Dialog.Root>
  )
  return (
    <>
      {(mode === 'workspace' || mode === 'access') && (
        <ChoiceMenuCommand
          mode={mode}
          enabled={!blocked && !disabled && rows.length > 0}
          open={!!cursor}
          toggle={() => show(current.current ? null : openChoices(rows, false))}
        />
      )}
      {dialog}
    </>
  )
}

export function AccessIcon({ icon, size }: { icon: keyof typeof accessMarks; size: number }) {
  const mark = accessMarks[icon]
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox={mark.viewBox} fill="currentColor">
      {mark.paths.map((path, index) => (
        <path key={index} {...path} />
      ))}
    </svg>
  )
}
