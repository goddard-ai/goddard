import type { Environment, EnvironmentOption } from './execution-environment'
import { useContext, useState } from 'react'
import { Dialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { accessOptions, accessPreferences, type AccessMode } from './access-mode'
import { AccessIcon, KeyboardChoicePicker } from './workspace-keyboard-picker'
import { PickerIcon } from './picker-icon'
import styles from './access-picker.style'

const Action = createButton(() => styles.action)

export function AccessPicker({
  scope,
  project,
  mode,
  disabled,
  environments,
  chooseEnvironment,
  choose,
}: {
  scope: string | null
  project: string
  mode: AccessMode
  disabled: boolean
  environments: EnvironmentOption[]
  chooseEnvironment: (value: Environment) => void
  choose: (mode: AccessMode) => Promise<boolean>
}) {
  const locale = useContext(DesktopLanguage)
  const [confirm, setConfirm] = useState(false)
  const [error, setError] = useState<string>()
  async function apply(next: AccessMode, confirmed = false) {
    if (disabled) return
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
  return (
    <>
      <KeyboardChoicePicker
        mode="access"
        rows={[...accessOptions(locale, mode), ...environments]}
        blocked={confirm}
        disabled={disabled}
        choose={(row) => {
          if (row.kind === 'environment' && !row.disabled) chooseEnvironment(row.value)
          if (row.kind === 'access') void apply(row.value)
        }}
      />
      <Dialog.Root open={confirm} onOpenChange={setConfirm}>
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
