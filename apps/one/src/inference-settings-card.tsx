import { SettingTitle } from './setting-title'
import type { ProviderHeader } from './settings-search'
import { One } from 'one'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useState, useContext } from 'react'
import type { InferenceProvider } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AccessIcon } from './workspace-keyboard-picker'
import {
  inferenceProviders,
  configField,
  type InferenceDraft,
  type InferenceValues,
} from './inference-settings'
import shared from './daemon-settings-page.style'
import styles from './inference-settings-card.style'

const Trigger = createButton(() => styles.trigger)
const Apply = createButton(() => styles.apply)
const Remove = createButton(() => styles.remove)
const Link = createButton(() => styles.button)

export function InferenceSettingsCard({
  header,
  kinds,
  values,
  draft,
  save,
  pending,
  revision,
}: {
  header: ProviderHeader | null
  kinds: InferenceProvider[]
  values: InferenceValues
  draft: InferenceDraft
  save: (remove?: InferenceProvider) => void
  pending: boolean
  revision: number
}) {
  const locale = useContext(DesktopLanguage)
  const [expanded, setExpanded] = useState<InferenceProvider>()
  const [, redraw] = useState(0)
  const [linkFailed, setLinkFailed] = useState(false)
  function field(kind: InferenceProvider, key: boolean, label: string, placeholder: string) {
    const entry = draft.field(kind)
    return (
      <Input
        key={kind + revision + String(key)}
        type={key ? 'password' : 'text'}
        disabled={pending}
        aria-label={inferenceProviders[kind].name + ' ' + label}
        className={styles.input}
        placeholder={placeholder}
        defaultValue={key ? entry?.key : undefined}
        value={key ? undefined : (entry?.config ?? values[kind].config)}
        onValueChange={(value) => {
          draft.edit(kind, key ? 'key' : 'config', value, values[kind])
          redraw((n) => n + 1)
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat && !pending && draft.dirty()) save()
          }
        }}
      />
    )
  }
  return (
    <section className={styles.card}>
      {header && (
        <div className={styles.header}>
          <AccessIcon icon="zap" size={16} />
          <div className={shared.info}>
            <h2 className={shared.label}>
              <SettingTitle>{header.title}</SettingTitle>
            </h2>
            <div className={shared.description}>{header.description}</div>
          </div>
        </div>
      )}
      <div>
        {kinds.map((kind) => {
          const spec = inferenceProviders[kind]
          const { ready, stored } = values[kind]
          const open = expanded === kind
          const detail = [
            ...spec.contexts.map((context) => desktopText(locale, `inference.context_${context}`)),
            desktopText(locale, ready ? 'inference.key_configured' : 'inference.no_key'),
          ].join('  ·  ')
          const config = configField(kind)
          const configLabel = desktopText(
            locale,
            config === 'team_id' ? 'routing.vercel_team' : 'routing.cloudflare_account',
          )
          const label = desktopText(locale, 'inference.api_key')
          return (
            <div key={kind} className={styles.row}>
              <Trigger
                type="button"
                aria-expanded={open}
                onClick={() => {
                  setExpanded(open ? undefined : kind)
                  setLinkFailed(false)
                }}
              >
                <AccessIcon icon={spec.icon} size={14} />
                <span className={shared.info}>
                  <span className={shared.label}>{spec.name}</span>
                  <div className={shared.description}>{detail}</div>
                </span>
                <span className={styles.status} data-ready={ready}>
                  {desktopText(locale, ready ? 'inference.configured' : 'inference.not_configured')}
                </span>
                <AccessIcon icon={open ? 'chevron-down' : 'chevron-right'} size={13} />
              </Trigger>
              {open && (
                <div className={styles.body}>
                  <div className={shared.label}>{label}</div>
                  <div className={shared.description}>
                    {desktopText(
                      locale,
                      stored
                        ? 'inference.api_key_stored_description'
                        : 'inference.api_key_description',
                    )}
                  </div>
                  <div className={styles.field}>
                    {field(kind, true, label, desktopText(locale, spec.placeholder))}
                    <Link
                      type="button"
                      onClick={() =>
                        void One.Linking.open(spec.url).catch(() => setLinkFailed(true))
                      }
                    >
                      <AccessIcon icon="external-link" size={11} />
                      {desktopText(locale, 'inference.get_key')}
                    </Link>
                    {stored && (
                      <Remove type="button" disabled={pending} onClick={() => save(kind)}>
                        {desktopText(locale, 'inference.remove_key')}
                      </Remove>
                    )}
                  </div>
                  {linkFailed && <div role="alert">Could not open the provider website.</div>}
                  {config && (
                    <>
                      <div className={shared.label}>{configLabel}</div>
                      <div className={shared.description}>
                        {desktopText(
                          locale,
                          config === 'team_id'
                            ? 'routing.vercel_team_description'
                            : 'routing.cloudflare_account_description',
                        )}
                      </div>
                      <div className={styles.field}>
                        {field(
                          kind,
                          false,
                          configLabel,
                          desktopText(
                            locale,
                            config === 'team_id'
                              ? 'routing.optional'
                              : 'routing.cloudflare_account_placeholder',
                          ),
                        )}
                      </div>
                    </>
                  )}
                  <div className={styles.field}>
                    <Apply
                      type="button"
                      disabled={pending || !draft.dirty()}
                      onClick={() => save()}
                    >
                      {desktopText(locale, 'daemon.apply')}
                    </Apply>
                    <span className={styles.hint}>
                      {desktopText(locale, 'inference.apply_hint')}
                    </span>
                  </div>
                </div>
              )}
            </div>
          )
        })}
      </div>
    </section>
  )
}
