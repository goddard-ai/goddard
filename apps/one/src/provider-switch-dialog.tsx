import { DesktopFavorites } from './model-favorites'
import { AlertDialog } from 'one/ui'
import { useContext, useEffect, useRef } from 'react'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { providers } from './sidebar-model-detail'
import { AccessIcon } from './workspace-keyboard-picker'
import type { SwitchProposal } from './provider-switch'
import common from './archive-dialog.style'
import styles from './provider-switch-dialog.style'

const Action = createButton(() => common.row)

export function ProviderSwitchDialog({
  proposal,
  respond,
}: {
  proposal: SwitchProposal
  respond: (confirm: boolean) => void
}) {
  const locale = useContext(DesktopLanguage)
  const { openJev } = useContext(DesktopFavorites)
  const provider = providers[proposal.destination.provider].name
  const from = providers[proposal.source.provider].name
  const body = useRef<HTMLDivElement>(null)
  useEffect(() => {
    body.current?.querySelector('button')?.focus()
  }, [proposal])
  return (
    <AlertDialog.Root
      open
      onOpenChange={(next) => {
        if (!next) respond(false)
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup ref={body} className={common.dialog}>
          <div className={common.header}>
            <AlertDialog.Title className={common.title}>
              {desktopText(locale, 'provider_switch.title', { provider })}
            </AlertDialog.Title>
            <AlertDialog.Description className={common.description}>
              {desktopText(
                locale,
                proposal.returning
                  ? 'provider_switch.description_return'
                  : 'provider_switch.description_new',
                { from, provider },
              )}
            </AlertDialog.Description>
            <div className={common.description}>
              {desktopText(locale, 'provider_switch.estimate', { turns: proposal.turns })}
            </div>
            {proposal.missing && (
              <div className={styles.warning}>
                <AccessIcon icon="alert" size={12} />
                <span className={common.description}>
                  {desktopText(
                    locale,
                    proposal.owner.remote
                      ? 'provider_switch.needs_eval_backend_remote'
                      : 'provider_switch.needs_eval_backend',
                    { provider },
                  )}
                </span>
              </div>
            )}
          </div>
          <div className={common.buttons}>
            <Action type="button" onClick={() => respond(true)}>
              <AccessIcon icon="arrow-right" size={15} />
              {desktopText(locale, 'provider_switch.confirm', { provider })}
            </Action>
            {proposal.missing && !proposal.owner.remote && openJev && (
              <Action
                type="button"
                onClick={() => {
                  respond(false)
                  openJev()
                }}
              >
                <AccessIcon icon="settings" size={15} />
                {desktopText(locale, 'experiments.open_jev_settings')}
              </Action>
            )}
            <Action type="button" onClick={() => respond(false)}>
              <AccessIcon icon="x" size={15} />
              {desktopText(locale, 'common.cancel')}
            </Action>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
