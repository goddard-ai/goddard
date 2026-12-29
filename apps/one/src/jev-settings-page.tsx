import { SettingTitle } from './setting-title'
import { useSnapshot } from 'onyxia/valtio'
import { browserComposerPreferenceStorage } from '@waku/client'
import { JevTabs, type jevSections } from './jev-tabs'
import { titleReviews } from './title-quality'
import type { InferenceDraft } from './inference-settings'
import menu from './access-picker.style'
import { useContext, useState, useEffect, useRef } from 'react'
import { Menu } from 'one/ui'
import { SettingsModelPicker } from './settings-model-picker'
import { createButton } from 'onyxia/pandacss'
import type { EvalUsageStats, ProviderKind, ProviderModel, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { DesktopFavorites } from './model-favorites'
import { AccessIcon } from './workspace-keyboard-picker'
import { ProviderMark } from './provider-mark'
import { providers } from './sidebar-model-detail'
import { PickerIcon } from './picker-icon'
import { discoverPickerModels } from './model-discovery'
import type { PickerCatalog } from './model-picker'
import type { RoutingMode } from './routing-defaults'
import {
  jevMatches,
  backends,
  classes,
  routeChoices,
  routeEntry,
  routeId,
  routingTarget,
  testJev,
  type Backend,
  type JevEdit,
  type JevValues,
  type Rule,
} from './jev-settings'
import shared from './daemon-settings-page.style'
import styles from './jev-settings-page.style'

const Button = createButton(() => styles.button)

function SettingMenu<T extends string>({
  label,
  value,
  options,
  disabled,
  change,
}: {
  label: string
  value: T
  options: Record<T, string>
  disabled?: boolean
  change: (value: T) => void
}) {
  return (
    <Menu.Root>
      <Menu.Trigger
        disabled={disabled}
        className={styles.select}
        aria-label={label + ' ' + options[value]}
      >
        {options[value]}
      </Menu.Trigger>
      <Menu.Popup side="bottom" align="end" className={menu.menu} data-traits="true">
        {(Object.keys(options) as T[]).map((id) => (
          <Menu.Item
            key={id}
            className={menu.option}
            data-traits="true"
            role="menuitemradio"
            aria-checked={id === value}
            label={options[id]}
            onClick={() => change(id)}
          >
            <span className={menu.content}>
              <span className={menu.chipLabel}>{options[id]}</span>
            </span>
            {id === value && <PickerIcon icon="check" size={11} />}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

function ClassPicker({
  rule,
  values,
  catalog,
  change,
  disabled,
  label,
}: {
  rule: Rule
  values: JevValues
  catalog: PickerCatalog
  change: (edit: JevEdit) => Promise<boolean | undefined>
  disabled: boolean
  label: string
}) {
  const locale = useContext(DesktopLanguage)
  const { slots, recent } = useContext(DesktopFavorites)
  const current = routeEntry(values, rule)
  const selected = routeId(current)
  const title = current
    ? [
        providers[current.provider].name,
        catalog.get(current.provider)?.find((m) => m.id === current.model)?.name ??
          current.model ??
          desktopText(locale, 'routing.provider_default'),
        current.effort,
      ]
        .filter(Boolean)
        .join(' · ')
    : desktopText(locale, 'routing.no_override')
  return (
    <SettingsModelPicker
      label={label}
      title={title}
      selected={selected}
      triggerClass={styles.select}
      disabled={disabled}
      choices={(query) => routeChoices(locale, catalog, slots, recent, query, rule.scope)}
      change={(row) => change({ ...rule, target: row.target })}
    />
  )
}

export function JevSettingsPage({
  staged,
  client,
  values,
  change,
  pending,
  mode,
  setMode,
  query,
  sections,
  stats,
  previewTaskId,
}: {
  staged: InferenceDraft
  client: WakuClient
  values: JevValues
  change: (edit: JevEdit) => Promise<boolean | undefined>
  pending: boolean
  mode: RoutingMode
  setMode: (mode: RoutingMode) => boolean
  previewTaskId?: string
  query: string
  sections: ReturnType<typeof jevSections>
  stats?: EvalUsageStats
}) {
  const locale = useContext(DesktopLanguage)
  const [catalog, setCatalog] = useState(new Map<ProviderKind, ProviderModel[]>())
  const searching = !!query.trim()
  const [probe, setProbe] = useState('')
  const [testing, setTesting] = useState(false)
  const { enabled: rewriteTitles } = useSnapshot(titleReviews.state)
  const [titleError, setTitleError] = useState(false)
  const [modeError, setModeError] = useState(false)
  const generation = useRef(0)
  useEffect(() => {
    let live = true
    setCatalog(new Map())
    void discoverPickerModels(
      client,
      undefined,
      () => live,
      (kind, models) => setCatalog((old) => new Map(old).set(kind, models)),
    ).catch(() => {})
    return () => {
      live = false
    }
  }, [client])
  useEffect(() => {
    setProbe('')
    setTesting(false)
    return () => {
      generation.current++
    }
  }, [values.backend, values.ready, client])
  async function test() {
    const id = ++generation.current
    setTesting(true)
    setProbe(desktopText(locale, 'routing.testing'))
    try {
      const result = await testJev(client, values.backend, staged)
      if (id === generation.current) setProbe(desktopText(locale, 'routing.connection_ok', result))
    } catch {
      if (id === generation.current)
        setProbe(
          desktopText(locale, 'routing.connection_failed', {
            error: values.ready
              ? backends[values.backend]
              : desktopText(locale, 'routing.credential_missing_hint'),
          }),
        )
    } finally {
      if (id === generation.current) setTesting(false)
    }
  }
  function classCard(scope?: ProviderKind) {
    return (
      <div className={styles.card} key={scope ?? 'global'}>
        {scope && (
          <div className={styles.header}>
            <ProviderMark name={providers[scope].icon} size={16} />
            {providers[scope].name}
          </div>
        )}
        {classes.map((tier) => {
          const label = desktopText(locale, `routing.class_${tier}`)
          const count = scope
            ? stats?.providerRouteClassCounts[scope]?.[tier]
            : stats?.routeClassCounts[tier]
          return (
            <div key={tier} className={styles.row}>
              <div className={shared.info}>
                <h2 className={shared.label}>
                  <SettingTitle target={routingTarget(scope, tier)}>{label}</SettingTitle>
                </h2>
                <div className={shared.description}>
                  {desktopText(locale, `routing.class_${tier}_description`)}
                </div>
                {stats && (
                  <div className={shared.description}>
                    {desktopText(
                      locale,
                      scope ? 'routing.provider_class_route_count' : 'routing.class_route_count',
                      { count: count ?? 0 },
                    )}
                  </div>
                )}
              </div>
              <ClassPicker
                key={routeId(routeEntry(values, { scope, tier }))}
                rule={{ scope, tier }}
                values={values}
                disabled={pending}
                catalog={catalog}
                label={scope ? providers[scope].name + ' ' + label : label}
                change={change}
              />
            </div>
          )
        })}
      </div>
    )
  }
  const backend = desktopText(locale, 'routing.backend')
  const routing = desktopText(locale, 'jev.auto_model_routing')
  return (
    <>
      {jevMatches(locale, query) && (
        <>
          <div className={styles.card}>
            <div className={styles.row}>
              <AccessIcon icon="server" size={16} />
              <div className={shared.info}>
                <h2 className={shared.label}>
                  <SettingTitle>{backend}</SettingTitle>
                </h2>
                <div className={shared.description}>
                  {desktopText(locale, 'routing.backend_description')}
                </div>
              </div>
              <SettingMenu<Backend>
                label={backend}
                disabled={pending || testing}
                value={values.backend}
                options={backends}
                change={(backend) => change({ backend })}
              />
            </div>
            <div className={styles.row}>
              <AccessIcon icon="key-round" size={16} />
              <div className={shared.info}>
                <h2 className={shared.label}>
                  <SettingTitle>{desktopText(locale, 'routing.credential')}</SettingTitle>
                </h2>
                <div className={shared.description}>
                  {desktopText(
                    locale,
                    values.ready
                      ? 'routing.credential_configured'
                      : 'routing.credential_missing_hint',
                  )}
                </div>
              </div>
              <span className={values.ready ? styles.ready : styles.warning}>
                {desktopText(
                  locale,
                  values.ready ? 'routing.credential_ready' : 'routing.credential_needed',
                )}
              </span>
            </div>
            {!searching && (
              <div className={styles.footer}>
                <span role="status">{probe}</span>
                <Button type="button" disabled={testing || pending} onClick={() => void test()}>
                  {desktopText(locale, 'routing.test_connection')}
                </Button>
              </div>
            )}
          </div>
          <div className={styles.card}>
            <div className={styles.row}>
              <AccessIcon icon="fork" size={16} />
              <div className={shared.info}>
                <h2 className={shared.label}>
                  <SettingTitle>{routing}</SettingTitle>
                </h2>
                <div className={shared.description}>
                  {desktopText(locale, 'jev.auto_model_routing_description')}
                </div>
                {modeError && <div role="alert">Could not save routing preferences.</div>}
              </div>
              <SettingMenu<RoutingMode>
                label={routing}
                value={mode}
                options={{
                  show_in_model_picker: desktopText(locale, 'jev.auto_routing_picker'),
                  default_model: desktopText(locale, 'jev.auto_routing_default'),
                  disabled: desktopText(locale, 'jev.auto_routing_disabled'),
                }}
                change={(next) => setModeError(!setMode(next))}
              />
            </div>
          </div>
          <div className={styles.card}>
            <div className={styles.row}>
              <svg
                aria-hidden="true"
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinejoin="round"
                strokeLinecap="round"
              >
                <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13h8M8 17h8M8 9h2" />
              </svg>
              <div className={shared.info}>
                <h2 className={shared.label}>
                  <SettingTitle>{desktopText(locale, 'jev.title_rewrites_title')}</SettingTitle>
                </h2>
                <div className={shared.description}>
                  {desktopText(locale, 'jev.title_rewrites_description')}
                </div>
                {titleError && <div role="alert">Could not save title preferences.</div>}
              </div>
              <Button
                type="button"
                aria-pressed={rewriteTitles}
                onClick={() =>
                  setTitleError(
                    !titleReviews.set(!rewriteTitles, browserComposerPreferenceStorage()),
                  )
                }
              >
                {desktopText(
                  locale,
                  rewriteTitles ? 'auto_prompts.disable' : 'auto_prompts.enable',
                )}
              </Button>
            </div>
          </div>
          {classCard()}
          {catalog.size > 0 && (
            <h2 className={shared.groupTitle}>{desktopText(locale, 'routing.provider_classes')}</h2>
          )}
          {(Object.keys(providers) as ProviderKind[])
            .filter((kind) => catalog.has(kind))
            .map(classCard)}
        </>
      )}
      <JevTabs
        previewTaskId={previewTaskId}
        client={client}
        sections={sections}
        searching={searching}
        pending={pending}
        change={change}
      />
    </>
  )
}
