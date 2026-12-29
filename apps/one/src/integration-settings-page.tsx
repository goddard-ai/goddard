import type { IntegrationSnapshot, McpServerSetting, ProviderKind, WakuClient } from '@waku/client'
import { AlertDialog, Input, TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import type { CodingValues } from './coding-providers'
import { desktopText, type DesktopLocale } from './desktop-language'
import {
  changeIntegration,
  installedAgents,
  integrationCatalog,
  parseServer,
  serverDraft,
  toggleGrant,
  type IntegrationChange,
} from './integration-settings'
import { providers } from './sidebar-model-detail'
import { AccessIcon } from './workspace-keyboard-picker'
import styles from './integration-settings-page.style'

const logos = {
  atlassian: 'integration-atlassian',
  clickup: 'integration-clickup',
  figma: 'integration-figma',
  github: 'integration-github',
  linear: 'integration-linear',
  monday: 'integration-monday',
  notion: 'integration-notion',
  sentry: 'integration-sentry',
  stripe: 'integration-stripe',
  supabase: 'integration-supabase',
  vercel: 'integration-vercel',
} as const

type Connection = { id: string; variant: string; grants: ProviderKind[] }
type Removal = {
  name: string
  catalog: IntegrationSnapshot[]
  change: Extract<IntegrationChange, { type: 'server' | 'disconnectIntegration' }>
}
type Props = {
  client: WakuClient
  coding: CodingValues
  locale: DesktopLocale
  selected?: ProviderKind
}

export function IntegrationSettingsPage({ client, coding, locale, selected }: Props) {
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const [rows, setRows] = useState<IntegrationSnapshot[]>()
  const [servers, setServers] = useState<McpServerSetting[]>([])
  const [agents, setAgents] = useState<ProviderKind[]>([])
  const [connection, setConnection] = useState<Connection>()
  const [editor, setEditor] = useState<ReturnType<typeof serverDraft>>()
  const [invalid, setInvalid] = useState<Parameters<typeof desktopText>[1]>()
  const [removal, setRemoval] = useState<Removal>()
  const [pendingId, setPendingId] = useState<string>()
  const pending = pendingId !== undefined
  const [failed, setFailed] = useState(false)
  const key = useRef('')
  const busy = useRef(false)
  const active = useRef(false)
  const generation = useRef(0)
  async function reload() {
    const request = ++generation.current
    try {
      const [catalog, read] = await Promise.all([
        integrationCatalog(client),
        client.request({ type: 'getSettings' }),
      ])
      if (!active.current || request !== generation.current) return
      if (read.type !== 'settings' || !read.settings.integrations_enabled) throw new Error()
      setRows(catalog)
      setServers(read.settings.mcp_servers ?? [])
    } catch {
      if (active.current && request === generation.current) setFailed(true)
    }
  }
  useEffect(() => {
    active.current = true
    const stop = client.subscribeSettings(() => {
      void reload()
    })
    void reload()
    return () => {
      stop()
      active.current = false
      generation.current++
      key.current = ''
    }
  }, [client])
  const probeKey = JSON.stringify([coding.disabled, coding.paths])
  useEffect(() => {
    let current = true
    setAgents([])
    void installedAgents(client, coding).then((list) => {
      if (current) setAgents(list)
    })
    return () => {
      current = false
    }
  }, [client, probeKey])
  useEffect(() => {
    if (connection && rows?.some((row) => row.id === connection.id && row.configured))
      closeConnection()
  }, [rows, connection])
  function closeConnection() {
    key.current = ''
    setConnection(undefined)
  }
  async function submit(change: IntegrationChange, expected = rows) {
    if (busy.current || !expected) return
    busy.current = true
    const revision = generation.current
    setPendingId(change.type === 'server' ? (change.original?.id ?? '') : change.id)
    setFailed(false)
    setRemoval(undefined)
    if (change.type === 'connectIntegration') closeConnection()
    try {
      await changeIntegration(
        client,
        change,
        expected,
        () => active.current && generation.current === revision,
      )
      if (active.current && change.type === 'server' && editor?.original === change.original)
        setEditor(undefined)
    } catch {
      if (active.current) setFailed(true)
    } finally {
      if (active.current) await reload()
      busy.current = false
      if (active.current) setPendingId(undefined)
    }
  }
  function button(label: string, click: () => void, pressed?: boolean) {
    return (
      <button
        key={label}
        type="button"
        className={styles.button}
        disabled={pending}
        aria-pressed={pressed}
        onClick={click}
      >
        {label}
      </button>
    )
  }
  function grants(assigned: ProviderKind[] = [], change: (next: ProviderKind[]) => void) {
    return (
      <div className={styles.row}>
        {t('integrations.agents')}
        {agents.map((kind) =>
          button(
            providers[kind].name,
            () => change(toggleGrant(assigned, kind)),
            assigned.includes(kind),
          ),
        )}
      </div>
    )
  }
  const defaults = selected && agents.includes(selected) ? [selected] : []
  function openServer(server?: McpServerSetting) {
    setInvalid(undefined)
    setEditor(serverDraft(server, defaults))
  }
  function serverForm(draft: ReturnType<typeof serverDraft>) {
    const fields =
      draft.transport === 'stdio'
        ? (['name', 'command', 'args', 'env'] as const)
        : (['name', 'url', 'headers'] as const)
    function save() {
      const result = parseServer(
        draft,
        [...(rows ?? []), ...servers].map((row) => row.id),
      )
      if (typeof result === 'string') return setInvalid(result)
      void submit({ type: 'server', original: draft.original, replacement: result })
    }
    return (
      <div className={styles.form}>
        <strong>{t(draft.original ? 'mcp_servers.edit_server' : 'mcp_servers.add_server')}</strong>
        {fields.map((field) => {
          const props = {
            value: draft[field],
            readOnly: pending,
            className: styles.input,
            'aria-label': t(`mcp_servers.${field}`),
            placeholder: t(`mcp_servers.${field}_placeholder`),
            onValueChange: (value: string) =>
              setEditor((previous) => previous && { ...previous, [field]: value }),
          }
          return (
            <div key={field} className={styles.field}>
              <strong>{t(`mcp_servers.${field}`)}</strong>
              {t(`mcp_servers.${field}_description`)}
              {field === 'args' || field === 'env' || field === 'headers' ? (
                <TextArea {...props} />
              ) : (
                <Input {...props} />
              )}
              {field === 'name' && (
                <div className={styles.row}>
                  {t('mcp_servers.transport')}
                  {(['stdio', 'http'] as const).map((transport) =>
                    button(
                      t(`mcp_servers.transport_${transport}`),
                      () => setEditor({ ...draft, transport }),
                      draft.transport === transport,
                    ),
                  )}
                </div>
              )}
            </div>
          )
        })}
        {grants(draft.providers, (providers) => setEditor({ ...draft, providers }))}
        {invalid && <div role="alert">{t(invalid)}</div>}
        <div className={styles.actions}>
          {button(t('common.cancel'), () => setEditor(undefined))}
          {button(t('common.save'), save)}
        </div>
      </div>
    )
  }
  const custom = removal?.change.type === 'server'
  return (
    <div className={styles.page}>
      {failed && (
        <div role="alert">
          {t('sidebar.status_failed')}{' '}
          {button(t('common.retry'), () => {
            setFailed(false)
            void reload()
          })}
        </div>
      )}
      {!rows && !failed && t('integrations.loading')}
      {rows && (
        <>
          <div className={styles.card}>{t('integrations.description')}</div>
          {rows.map(({ id, name, summary, configured, auth, variants }) => {
            const edit = connection?.id === id ? connection : undefined
            const signIn = configured?.auth === 'needsAuth'
            return (
              <section className={styles.card} key={id} aria-label={name}>
                <div className={styles.row}>
                  <span data-service={id}>
                    <AccessIcon
                      size={15}
                      icon={Object.hasOwn(logos, id) ? logos[id as keyof typeof logos] : 'server'}
                    />
                  </span>
                  <div className={styles.details}>
                    <strong>{name}</strong>
                    <span className={styles.status} data-auth={configured?.auth}>
                      {t(
                        signIn
                          ? 'integrations.sign_in_required'
                          : configured?.auth === 'connected'
                            ? 'integrations.connected'
                            : 'integrations.not_connected',
                      )}
                    </span>
                    <div>{summary}</div>
                  </div>
                  {pendingId === id ? (
                    <span role="status">{t('common.checking')}</span>
                  ) : signIn ? (
                    button(
                      t('integrations.sign_in'),
                      () => void submit({ type: 'startIntegrationAuth', id }),
                    )
                  ) : configured ? (
                    button(t('integrations.disconnect'), () =>
                      setRemoval({
                        name,
                        catalog: rows,
                        change: { type: 'disconnectIntegration', id },
                      }),
                    )
                  ) : (
                    !edit &&
                    variants[0] &&
                    button(t('integrations.connect'), () => {
                      key.current = ''
                      setConnection({ id, variant: variants[0]!.id, grants: defaults })
                    })
                  )}
                </div>
                {configured
                  ? grants(
                      configured.providers,
                      (providers) =>
                        void submit({ type: 'setIntegrationProviders', id, providers }),
                    )
                  : edit && (
                      <div className={styles.form}>
                        {variants.length > 1 && (
                          <div className={styles.row}>
                            {variants.map((v) =>
                              button(
                                v.label,
                                () => setConnection({ ...edit, variant: v.id }),
                                edit.variant === v.id,
                              ),
                            )}
                          </div>
                        )}
                        {grants(edit.grants, (grants) => setConnection({ ...edit, grants }))}
                        {auth !== 'oauth' && (
                          <>
                            {t('integrations.api_key_hint')}
                            <Input
                              type="password"
                              readOnly={pending}
                              className={styles.input}
                              aria-label={t('integrations.api_key')}
                              placeholder={t('integrations.api_key_placeholder')}
                              onValueChange={(value) => {
                                key.current = value
                              }}
                            />
                          </>
                        )}
                        <div className={styles.actions}>
                          {button(t('common.cancel'), closeConnection)}
                          {button(
                            t('integrations.connect'),
                            () =>
                              void submit({
                                type: 'connectIntegration',
                                id,
                                variantId: edit.variant,
                                providers: edit.grants,
                                apiKey: key.current.trim() || null,
                              }),
                          )}
                        </div>
                      </div>
                    )}
              </section>
            )
          })}
          <section className={styles.card}>
            <div className={styles.row}>
              <AccessIcon icon="server" size={15} />
              <div className={styles.details}>
                <strong>{t('mcp_servers.title')}</strong>
                <div>{t('mcp_servers.description')}</div>
              </div>
              {button(t('mcp_servers.add_server'), () => openServer())}
            </div>
            {editor && !editor.original && serverForm(editor)}
          </section>
          {servers.map((server) => {
            const name = server.name || server.id
            return (
              <section key={server.id} className={styles.card} aria-label={name}>
                <div className={styles.row}>
                  <AccessIcon icon="server" size={15} />
                  <div className={styles.details}>
                    <strong>{name}</strong>
                    <span className={styles.status}>
                      {t(`mcp_servers.transport_${server.transport}`)}
                    </span>
                    <div>
                      {server.transport === 'stdio'
                        ? [server.command, ...(server.args ?? [])].join(' ')
                        : server.url}
                    </div>
                  </div>
                  {button(t('mcp_servers.edit'), () => openServer(server))}
                  {button(t('common.remove'), () =>
                    setRemoval({
                      name,
                      catalog: rows,
                      change: { type: 'server', original: server },
                    }),
                  )}
                </div>
                {editor?.original?.id === server.id
                  ? serverForm(editor)
                  : grants(
                      server.providers,
                      (providers) =>
                        void submit({
                          type: 'server',
                          original: server,
                          replacement: { ...server, providers },
                        }),
                    )}
              </section>
            )
          })}
        </>
      )}
      {removal && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) setRemoval(undefined)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={styles.dialog}>
              <AlertDialog.Title>
                {desktopText(
                  locale,
                  custom ? 'mcp_servers.confirm_remove' : 'integrations.confirm_disconnect',
                  { name: removal.name },
                )}
              </AlertDialog.Title>
              <AlertDialog.Description>
                {t(
                  custom
                    ? 'mcp_servers.confirm_remove_detail'
                    : 'integrations.confirm_disconnect_detail',
                )}
              </AlertDialog.Description>
              <div className={styles.actions}>
                {button(t('common.cancel'), () => setRemoval(undefined))}
                {button(
                  t(custom ? 'common.remove' : 'integrations.disconnect'),
                  () => void submit(removal.change, removal.catalog),
                )}
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </div>
  )
}
