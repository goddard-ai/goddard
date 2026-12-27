import type { InferenceDraft } from './inference-settings'
import menu from './access-picker.style'
import { useContext, useState, useEffect, useRef, useMemo } from 'react'
import { Menu, Popover, Input, VirtualList } from 'one/ui'
import type { VirtualListHandle } from 'one'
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
  backends,
  classes,
  routeChoices,
  routeEntry,
  routeId,
  testJev,
  type Backend,
  type JevEdit,
  type JevValues,
  type Rule,
  type RouteChoice,
} from './jev-settings'
import shared from './daemon-settings-page.style'
import picker from './model-picker-control.style'
import search from './composer-workspace.style'
import keyboard from './workspace-keyboard-picker.style'
import styles from './jev-settings-page.style'

const Button = createButton(() => styles.button)
const Pick = createButton(() => picker.pick)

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
  change: (edit: JevEdit) => void
  disabled: boolean
  label: string
}) {
  const locale = useContext(DesktopLanguage)
  const { slots, recent } = useContext(DesktopFavorites)
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState<string>()
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<VirtualListHandle>(null)
  const current = routeEntry(values, rule)
  const selected = routeId(current)
  const rows = useMemo(
    () => (open ? routeChoices(locale, catalog, slots, recent, query, rule.scope) : []),
    [open, locale, catalog, slots, recent, query, rule.scope],
  )
  const index = Math.max(
    0,
    rows.findIndex((item) => item.key === (active ?? selected)),
  )
  useEffect(() => {
    if (!open) return
    const frame = requestAnimationFrame(() => input.current?.focus())
    return () => cancelAnimationFrame(frame)
  }, [open])
  useEffect(() => {
    if (open && rows.length)
      list.current?.scrollToIndex({ index, animated: false, viewPosition: 0.5 })
  }, [index, open, rows.length])
  function choose(row: RouteChoice) {
    setOpen(false)
    if (row.key !== selected) change({ ...rule, target: row.target })
  }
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
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        setQuery('')
        setActive(undefined)
      }}
    >
      <Popover.Trigger
        className={styles.select}
        aria-label={label + ' ' + title}
        disabled={disabled}
      >
        {title}
      </Popover.Trigger>
      {open && (
        <Popover.Popup
          side="bottom"
          align="end"
          sideOffset={6}
          className={picker.panel}
          aria-label={label}
        >
          <div className={picker.body}>
            <div className={search.header}>
              <div className={search.field}>
                <PickerIcon icon="search" />
                <Input
                  className={search.input}
                  ref={input}
                  aria-label={desktopText(locale, 'input.search_models')}
                  placeholder={desktopText(locale, 'input.search_models')}
                  value={query}
                  onValueChange={(v) => {
                    setQuery(v)
                    setActive(undefined)
                  }}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing) return
                    if (event.key === 'Escape' && query) {
                      setQuery('')
                      setActive(undefined)
                    } else if (event.key === 'Enter' && rows[index]) choose(rows[index]!)
                    else if ((event.key === 'ArrowUp' || event.key === 'ArrowDown') && rows.length)
                      setActive(
                        rows[
                          (index + (event.key === 'ArrowUp' ? -1 : 1) + rows.length) % rows.length
                        ]!.key,
                      )
                    else return
                    event.preventDefault()
                    event.stopPropagation()
                  }}
                />
              </div>
            </div>
            <div className={picker.list}>
              {rows.length ? (
                <VirtualList
                  ref={list}
                  items={rows}
                  itemKey={(row) => row.key}
                  estimatedRowHeight={58}
                  style={{ flex: 1, minHeight: 0 }}
                  renderItem={(row) => (
                    <div
                      className={picker.row}
                      data-selected={selected === row.key}
                      data-active={rows[index]?.key === row.key}
                    >
                      <Pick
                        type="button"
                        aria-pressed={selected === row.key}
                        onClick={() => choose(row)}
                      >
                        <span className={picker.detail}>
                          <span className={keyboard.name}>{row.label}</span>
                          <span className={keyboard.provider}>
                            {row.target && (
                              <ProviderMark name={providers[row.target.provider].icon} size={12} />
                            )}
                            {row.subtitle}
                          </span>
                        </span>
                      </Pick>
                    </div>
                  )}
                />
              ) : (
                <div role="status" className={picker.empty}>
                  {desktopText(locale, 'models.none_found')}
                </div>
              )}
            </div>
          </div>
        </Popover.Popup>
      )}
    </Popover.Root>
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
  searching,
}: {
  staged: InferenceDraft
  client: WakuClient
  values: JevValues
  change: (edit: JevEdit) => void
  pending: boolean
  mode: RoutingMode
  setMode: (mode: RoutingMode) => boolean
  searching: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const [catalog, setCatalog] = useState(new Map<ProviderKind, ProviderModel[]>())
  const [stats, setStats] = useState<EvalUsageStats>()
  const [probe, setProbe] = useState('')
  const [testing, setTesting] = useState(false)
  const [modeError, setModeError] = useState(false)
  const generation = useRef(0)
  useEffect(() => {
    let live = true
    setCatalog(new Map())
    setStats(undefined)
    void discoverPickerModels(
      client,
      undefined,
      () => live,
      (kind, models) => setCatalog((old) => new Map(old).set(kind, models)),
    ).catch(() => {})
    void client
      .request({ type: 'loadEvalUsage' })
      .then((reply) => {
        if (live && reply.type === 'evalUsage') setStats(reply.stats)
      })
      .catch(() => {})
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
                <h2 className={shared.label}>{label}</h2>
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
      <div className={styles.card}>
        <div className={styles.row}>
          <AccessIcon icon="server" size={16} />
          <div className={shared.info}>
            <h2 className={shared.label}>{backend}</h2>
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
            <h2 className={shared.label}>{desktopText(locale, 'routing.credential')}</h2>
            <div className={shared.description}>
              {desktopText(
                locale,
                values.ready ? 'routing.credential_configured' : 'routing.credential_missing_hint',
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
            <h2 className={shared.label}>{routing}</h2>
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
      {classCard()}
      {catalog.size > 0 && (
        <h2 className={shared.groupTitle}>{desktopText(locale, 'routing.provider_classes')}</h2>
      )}
      {(Object.keys(providers) as ProviderKind[])
        .filter((kind) => catalog.has(kind))
        .map(classCard)}
    </>
  )
}
