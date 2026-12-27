import type { Environment, EnvironmentOption } from './execution-environment'
import { createContext, useContext, useEffect, useState } from 'react'
import { Dialog, Menu, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { accessMenu, accessPreferences, type AccessMode } from './access-mode'
import { AccessIcon, KeyboardChoicePicker } from './workspace-keyboard-picker'
import { PickerIcon } from './picker-icon'
import styles from './access-picker.style'
import chip from './composer-workspace.style'
import hint from './goal-chip.style'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { effortKeys } from './workspace-keyboard'

export const ComposerAccess = createContext<React.ReactNode>(null)

const Action = createButton(() => styles.action)

export function AccessPicker({
  scope,
  project,
  mode,
  disabled,
  showChip,
  blocked,
  environments,
  chooseEnvironment,
  choose,
}: {
  scope: string | null
  project: string
  mode: AccessMode
  disabled: boolean
  showChip: boolean
  blocked: boolean
  environments: EnvironmentOption[]
  chooseEnvironment: (value: Environment) => void
  choose: (mode: AccessMode) => Promise<boolean>
}) {
  const locale = useContext(DesktopLanguage)
  const [confirm, setConfirm] = useState(false)
  const [error, setError] = useState<string>()
  async function apply(next: AccessMode, confirmed = false) {
    if (blocked || disabled) return
    setError(undefined)
    if (next === 'fullAccess' && !confirmed && !accessPreferences(scope).acknowledged) {
      setConfirm(true)
      return
    }
    setConfirm(false)
    try {
      if (await choose(next)) {
        try {
          accessPreferences(scope).remember(project, next, confirmed)
        } catch {
          setError('Access changed for this task, but the default could not be saved.')
        }
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not change access.')
    }
  }
  const menu = accessMenu(locale, mode, environments, disabled)
  const [shortcut, setShortcut] = useState<string>()
  useEffect(() => {
    setShortcut(effortKeys(desktopShortcutProfile(), 'access').hint)
  }, [])
  useEffect(() => {
    if (blocked) setConfirm(false)
  }, [blocked])
  const title = desktopText(locale, 'mode.choose')
  type Row = (typeof menu.modes)[number] | EnvironmentOption
  function select(row: Row) {
    if (blocked || row.disabled) return
    if (row.kind === 'environment') chooseEnvironment(row.value)
    else void apply(row.value)
  }
  function option(row: Row) {
    return (
      <Menu.Item
        key={row.value}
        label={row.label}
        aria-checked={row.selected}
        role="menuitemradio"
        className={styles.option}
        disabled={row.disabled}
        onClick={() => select(row)}
      >
        <AccessIcon icon={row.icon} size={14} />
        <span className={styles.content}>
          <span className={styles.name} data-selected={row.selected} data-disabled={row.disabled}>
            {row.label}
          </span>
          <span className={styles.description}>{row.description}</span>
        </span>
        {row.selected && <PickerIcon icon="check" size={11} />}
      </Menu.Item>
    )
  }
  return (
    <>
      {showChip && (
        <Menu.Root>
          <Tooltip.Root>
            <Tooltip.Trigger
              render={
                <Menu.Trigger
                  disabled={blocked}
                  className={chip.chip}
                  aria-label={[title, menu.label, menu.environmentLabel].filter(Boolean).join(', ')}
                />
              }
            >
              <span className={styles.icon}>
                <AccessIcon icon={menu.icon} size={14} />
              </span>
              <span className={styles.chipLabel}>{menu.label}</span>
            </Tooltip.Trigger>
            <Tooltip.Popup side="top" sideOffset={6} className={hint.tooltip}>
              {title}
              {shortcut && <span className={styles.shortcut}>{shortcut}</span>}
            </Tooltip.Popup>
          </Tooltip.Root>
          <Menu.Popup side="top" align="start" className={styles.menu}>
            {menu.modes.map(option)}
            {environments.length > 0 && (
              <>
                <Menu.Separator className={styles.separator} />
                <Menu.Group>
                  <Menu.GroupLabel className={styles.section}>
                    {desktopText(locale, 'sandbox.environment')}
                  </Menu.GroupLabel>
                  {environments.map(option)}
                </Menu.Group>
              </>
            )}
          </Menu.Popup>
        </Menu.Root>
      )}
      <KeyboardChoicePicker
        mode="access"
        rows={[...menu.modes, ...environments]}
        blocked={blocked || confirm}
        disabled={disabled}
        choose={(row) => {
          if (row.kind === 'access') void apply(row.value)
          else if (row.kind === 'environment') select(row)
        }}
      />
      <Dialog.Root open={!blocked && confirm} onOpenChange={setConfirm}>
        <Dialog.Viewport>
          <Dialog.Backdrop />
          <Dialog.Popup className={styles.card}>
            <div className={styles.header}>
              <Dialog.Title className={styles.title}>
                {desktopText(locale, 'full_access.confirm_title')}
              </Dialog.Title>
              <Dialog.Description>
                {desktopText(locale, 'full_access.confirm_description')}
              </Dialog.Description>
              <div>{desktopText(locale, 'full_access.confirm_effect')}</div>
            </div>
            <div className={styles.actions}>
              <Action
                type="button"
                autoFocus
                disabled={disabled}
                onClick={() => void apply('fullAccess', true)}
              >
                <AccessIcon icon="lock-open" size={15} />
                {desktopText(locale, 'full_access.confirm_enable')}
              </Action>
              <Action type="button" onClick={() => setConfirm(false)}>
                <PickerIcon icon="close" size={15} />
                {desktopText(locale, 'common.cancel')}
              </Action>
            </div>
          </Dialog.Popup>
        </Dialog.Viewport>
      </Dialog.Root>
      {error && <div role="alert">{error}</div>}
    </>
  )
}
