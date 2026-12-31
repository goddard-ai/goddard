import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { CloseDialog } from './close-dialog'

export function TerminalCloseDialog({
  targets,
  title,
  running,
  unsaved = 0,
  uncertain = false,
  confirm,
  cancel,
}: {
  targets: readonly string[] | null
  title?: string
  running: boolean
  unsaved?: number
  uncertain?: boolean
  confirm: () => void
  cancel: () => void
}) {
  const count = targets?.length ?? 0
  const locale = useContext(DesktopLanguage)
  const name = title?.trim()
  return (
    <CloseDialog
      kind="terminal"
      focusCancel={unsaved > 0}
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
        ...(unsaved
          ? [
              desktopText(
                locale,
                uncertain ? 'terminal.close_save_uncertain' : 'terminal.close_unsaved',
                { count: unsaved },
              ),
            ]
          : []),
      ]}
      label={desktopText(locale, unsaved ? 'terminal.kill_discard' : 'terminal.kill')}
      icon="trash"
    />
  )
}
