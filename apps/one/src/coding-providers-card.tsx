import { SettingTitle } from './setting-title'
import type { ProviderHeader } from './settings-search'
import { useSnapshot } from 'onyxia/valtio'
import { maintenanceScript, type CodingTerminals, type Maintenance } from './coding-terminal'
import { CodingTerminalView } from './coding-terminal-view'
import { SettingsModelPicker } from './settings-model-picker'
import { supportsTitleModel, titleChoices, titleModelLabel } from './title-model'
import jev from './jev-settings-page.style'
import { One } from 'one'
import { setupSteps, setups } from './coding-setup'
import hint from './goal-chip.style'
import { Input, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState } from 'react'
import type { ProviderKind, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AccessIcon } from './workspace-keyboard-picker'
import { ProviderMark } from './provider-mark'
import { providers } from './sidebar-model-detail'
import { probeProviders, providerKinds, type ProbeResult } from './model-discovery'
import { agents, type CodingEdit, type CodingValues } from './coding-providers'
import shared from './daemon-settings-page.style'
import styles from './coding-providers-card.style'

const Action = createButton(() => styles.button)
const Expand = createButton(() => styles.expand)

function RunButton({
  kind,
  installed,
  action,
  updating,
  launch,
}: {
  kind: ProviderKind
  installed: boolean
  action: Maintenance
  updating?: boolean
  launch: (action: Maintenance) => void
}) {
  const locale = useContext(DesktopLanguage)
  const script = maintenanceScript(kind, installed, action)
  if (!script) return null
  return (
    <Tooltip.Root>
      <Tooltip.Trigger className={styles.button} onClick={() => launch(action)}>
        <svg
          aria-hidden="true"
          viewBox="0 0 24 24"
          width="11"
          height="11"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path
            d={
              action === 'update'
                ? 'M12 3v12m-5-5 5 5 5-5M3 15v4a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-4'
                : 'm4 17 6-6-6-6m8 14h8'
            }
          />
        </svg>
        {desktopText(
          locale,
          action === 'setup'
            ? 'providers.run_in_terminal'
            : updating
              ? 'providers.updating'
              : 'providers.update',
        )}
      </Tooltip.Trigger>
      <Tooltip.Popup className={hint.tooltip} side="top">
        {script}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

function SetupSection({
  kind,
  installed,
  launch,
}: {
  kind: ProviderKind
  installed: boolean
  launch?: (action: Maintenance) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [copied, setCopied] = useState<string>()
  const [failure, setFailure] = useState<string>()
  const setup = setups[kind]
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(undefined), 1500)
    return () => clearTimeout(timer)
  }, [copied])
  async function copy(command: string) {
    setFailure(undefined)
    try {
      if (!(await One.Clipboard.setString(command))) throw new Error()
      setCopied(command)
    } catch {
      setFailure('Could not copy the command.')
    }
  }
  return (
    <>
      <div className={shared.label}>{desktopText(locale, 'providers.setup')}</div>
      {setupSteps(kind, installed).map(({ label, command }) => {
        const name = desktopText(locale, label)
        return (
          <div key={label} className={styles.line}>
            <span className={styles.step}>{name}</span>
            <Tooltip.Root>
              <Tooltip.Trigger
                className={styles.command}
                aria-label={desktopText(locale, 'common.copy_named', { name: command })}
                onClick={() => void copy(command)}
              >
                {command}
              </Tooltip.Trigger>
              <Tooltip.Popup side="top" className={hint.tooltip}>
                {command}
              </Tooltip.Popup>
            </Tooltip.Root>
            <Expand
              type="button"
              aria-label={
                copied === command
                  ? desktopText(locale, 'common.copied')
                  : desktopText(locale, 'common.copy_named', { name })
              }
              onClick={() => void copy(command)}
            >
              <AccessIcon icon={copied === command ? 'check' : 'copy'} size={11} />
            </Expand>
          </div>
        )
      })}
      <div className={styles.field}>
        {launch && <RunButton kind={kind} installed={installed} action="setup" launch={launch} />}
        <Action
          type="button"
          onClick={() => {
            setFailure(undefined)
            void One.Linking.open(setup.docs_url).catch(() =>
              setFailure('Could not open the provider website.'),
            )
          }}
        >
          <AccessIcon icon="external-link" size={11} />
          {desktopText(locale, 'providers.docs')}
        </Action>
        {setup.api_key_env && (
          <span className={styles.hint}>
            {desktopText(locale, 'providers.api_key_hint', { var: setup.api_key_env })}
          </span>
        )}
      </div>
      {failure && <div role="alert">{failure}</div>}
    </>
  )
}

function BinaryPath({
  kind,
  path,
  pending,
  save,
}: {
  kind: ProviderKind
  path: string
  pending: boolean
  save: (edit: CodingEdit) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [value, setValue] = useState(path)
  return (
    <div className={styles.field}>
      <Input
        type="text"
        className={styles.input}
        disabled={pending}
        aria-label={agents[kind][0] + ' ' + desktopText(locale, 'providers.binary_path')}
        value={value}
        onValueChange={setValue}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.nativeEvent.isComposing) return
          event.preventDefault()
          event.stopPropagation()
          if (!pending && !event.repeat) {
            setValue(value.trim())
            if (value.trim() !== path) save({ coding: kind, path: value })
          }
        }}
      />
      {path && (
        <Action type="button" disabled={pending} onClick={() => save({ coding: kind, path: '' })}>
          {desktopText(locale, 'common.reset')}
        </Action>
      )}
    </div>
  )
}

type Results = Partial<Record<ProviderKind, ProbeResult | null>>
export function CodingProvidersCard({
  client,
  header,
  searching,
  kinds,
  values,
  pending,
  save,
  external,
  terminals,
  visible,
}: {
  client: WakuClient
  header: ProviderHeader | null
  searching: boolean
  kinds: ProviderKind[]
  values: CodingValues
  pending: boolean
  save: (edit: CodingEdit) => void
  external: boolean
  terminals: CodingTerminals
  visible: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const { runs, checks } = useSnapshot(terminals.state)
  const checkKey = JSON.stringify(checks)
  const [expanded, setExpanded] = useState<ProviderKind | undefined>(() =>
    providerKinds.find((kind) => runs[kind]),
  )
  const [revision, refresh] = useState(0)
  const [checking, setChecking] = useState(true)
  const [results, setResults] = useState<Results>({})
  const previous = useRef<{
    client: WakuClient
    revision: number
    paths: CodingValues['paths']
    checks: typeof checks
    results: Results
  } | null>(null)
  const { paths } = values
  const pathKey = JSON.stringify(paths)
  useEffect(() => {
    let active = true
    setChecking(true)
    const last = previous.current
    const reuse = last?.client === client && last.revision === revision
    const next: Results = reuse ? { ...last.results } : {}
    const targets = reuse
      ? providerKinds.filter(
          (kind) => last.paths[kind] !== paths[kind] || last.checks[kind] !== checks[kind],
        )
      : providerKinds
    if (reuse) {
      for (const kind of targets) delete next[kind]
      setResults({ ...next })
    }
    void probeProviders(
      client,
      targets,
      paths,
      true,
      () => active,
      (kind, result) => {
        next[kind] = result
      },
    ).then(() => {
      if (active) {
        previous.current = { client, revision, paths, checks, results: next }
        setResults(next)
        setChecking(false)
      }
    })
    return () => {
      active = false
    }
  }, [client, revision, pathKey, checkKey])
  return (
    <section className={header || kinds.length ? styles.card : styles.hidden}>
      {header && (
        <div className={styles.header}>
          <AccessIcon icon="bot" size={16} />
          <div className={shared.info}>
            <h2 className={shared.label}>
              <SettingTitle>{header.title}</SettingTitle>
            </h2>
            <div className={shared.description}>{header.description}</div>
          </div>
          {!searching && (
            <Action
              type="button"
              disabled={checking || pending}
              onClick={() => refresh((r) => r + 1)}
            >
              <AccessIcon icon="rotate-cw" size={11} />
              {desktopText(locale, checking ? 'common.checking' : 'common.refresh')}
            </Action>
          )}
        </div>
      )}
      <div>
        {providerKinds.map((kind) => {
          const run = runs[kind]
          const show = kinds.includes(kind)
          if (!show && !run) return null
          const [provider, command] = agents[kind]
          const result = results[kind]
          const probe = result?.probe
          const installed = probe?.installed
          function launch(action: Maintenance) {
            if (installed === undefined || external || !visible) return
            setExpanded(kind)
            void terminals.launch(kind, installed, action, locale)
          }
          const enabled = !values.disabled.includes(kind)
          const count = probe?.models.length ?? 0
          const path = values.paths[kind] ?? ''
          const open = expanded === kind
          const detail = !result
            ? checking
              ? desktopText(locale, 'common.checking')
              : desktopText(locale, 'providers.check_failed', {
                  command,
                  error: desktopText(locale, 'status_markers.failed'),
                })
            : !installed
              ? desktopText(locale, 'providers.not_detected_as', { command })
              : [
                  probe?.path,
                  !enabled
                    ? desktopText(locale, 'providers.disabled_for_new_tasks')
                    : count
                      ? desktopText(
                          locale,
                          count === 1 ? 'providers.model_count_one' : 'providers.model_count_many',
                          { count },
                        )
                      : null,
                ]
                  .filter(Boolean)
                  .join('  ·  ')
          const caption = checking
            ? desktopText(locale, 'common.checking')
            : !result
              ? detail
              : path
                ? installed
                  ? desktopText(locale, 'providers.using_override', { path })
                  : desktopText(locale, 'providers.invalid_override')
                : probe?.path
                  ? desktopText(locale, 'providers.detected_at', { path: probe.path })
                  : desktopText(locale, 'providers.searches_path', { command })
          return (
            <div key={kind} className={show ? styles.row : styles.hidden}>
              <div className={styles.line}>
                <div className={styles.mark}>
                  <ProviderMark name={providers[kind].icon} size={24} />
                  <span
                    className={styles.dot}
                    data-state={!installed ? 'missing' : enabled ? 'enabled' : 'disabled'}
                  />
                </div>
                <div className={shared.info}>
                  <span className={shared.label}>
                    <SettingTitle target={'coding/' + kind}>{provider}</SettingTitle>
                  </span>
                  {result?.version && <span className={styles.status}> v{result.version}</span>}
                  <div className={shared.description}>{detail}</div>
                </div>
                {installed && !external && (
                  <RunButton
                    kind={kind}
                    installed
                    action="update"
                    updating={run?.action === 'update'}
                    launch={launch}
                  />
                )}
                {installed === false && (
                  <Action type="button" onClick={() => setExpanded(kind)}>
                    {desktopText(locale, 'providers.set_up')}
                  </Action>
                )}
                <Expand
                  type="button"
                  aria-expanded={open}
                  aria-label={desktopText(
                    locale,
                    open ? 'providers.hide_settings' : 'providers.show_settings',
                    { provider },
                  )}
                  onClick={() => setExpanded(open ? undefined : kind)}
                >
                  <AccessIcon icon={open ? 'chevron-down' : 'chevron-right'} size={13} />
                </Expand>
                {installed && (
                  <button
                    type="button"
                    role="switch"
                    aria-label={desktopText(
                      locale,
                      enabled ? 'providers.disable' : 'providers.enable',
                      { provider },
                    )}
                    aria-checked={enabled}
                    disabled={pending}
                    className={enabled ? shared.on : shared.off}
                    onClick={() => save({ coding: kind, enabled: !enabled })}
                  >
                    <span className={shared.thumb} />
                  </button>
                )}
              </div>
              {(open || run) && (
                <div hidden={!open} className={styles.editor}>
                  {installed !== undefined && (
                    <SetupSection
                      kind={kind}
                      installed={installed}
                      launch={external ? undefined : launch}
                    />
                  )}
                  {run && (
                    <CodingTerminalView
                      key={run.id}
                      client={client}
                      kind={kind}
                      terminals={terminals}
                      visible={visible && show && open}
                    />
                  )}
                  <div className={shared.label}>{desktopText(locale, 'providers.binary_path')}</div>
                  <div className={shared.description}>
                    {desktopText(locale, 'providers.binary_path_description', {
                      provider: providers[kind].name,
                    })}
                  </div>
                  <BinaryPath key={path} kind={kind} path={path} pending={pending} save={save} />
                  <div className={styles.hint}>{caption}</div>
                  {open && supportsTitleModel(kind) && (
                    <div className={styles.titleModel}>
                      <div className={shared.info}>
                        <div className={shared.label}>
                          {desktopText(locale, 'providers.title_model')}
                        </div>
                        <div className={shared.description}>
                          {desktopText(locale, 'providers.title_model_description')}
                        </div>
                      </div>
                      <SettingsModelPicker
                        label={desktopText(locale, 'providers.title_model')}
                        title={titleModelLabel(
                          locale,
                          kind,
                          probe?.models ?? [],
                          values.titles[kind],
                        )}
                        selected={values.titles[kind] ?? ''}
                        disabled={pending}
                        triggerClass={jev.titleSelect}
                        choices={(query) => titleChoices(locale, kind, probe?.models ?? [], query)}
                        change={(row) => save({ coding: kind, titleModel: row.target.model })}
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )
        })}
      </div>
    </section>
  )
}
