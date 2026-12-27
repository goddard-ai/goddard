import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { CloseDialog } from './close-dialog'

export function TerminalCloseDialog({
  targets,
  title,
  running,
  confirm,
  cancel,
}: {
  targets: readonly string[] | null
  title?: string
  running: boolean
  confirm: () => void
  cancel: () => void
}) {
  const count = targets?.length ?? 0
  const locale = useContext(DesktopLanguage)
  const name = title?.trim()
  return (
    <CloseDialog
      kind="terminal"
      request={count ? targets : null}
      cancel={cancel}
      confirm={confirm}
      title={
        count > 1
          ? desktopText(locale, 'terminal.close_group_title', { count })
          : name
            ? desktopText(locale, 'terminal.close_title_named', { name })
            : desktopText(locale, 'terminal.close_title')
      }
      lines={[
        desktopText(
          locale,
          count > 1
            ? 'terminal.close_group_description'
            : running
              ? 'terminal.close_description'
              : 'terminal.close_unknown_description',
        ),
      ]}
      label={desktopText(locale, 'terminal.kill')}
      icon="trash"
    />
  )
}
