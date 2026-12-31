import { useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { AlertDialog, Input, TextArea } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { proxy, useSnapshot } from 'onyxia/valtio'
import type {
  AgentSession,
  AutomationInput,
  Project,
  ProviderKind,
  ProviderModel,
  WakuClient,
} from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { automationModelChoices, validateAutomation, type AutomationDraft } from './automation-editor'
import { discoverPickerModels } from './model-discovery'
import { SettingsModelPicker } from './settings-model-picker'
import { isProjectlessPath } from './projectless'
import { providers } from './sidebar-model-detail'
import { appearanceIcons } from './appearance-icons'
import { commandIcons } from './command-icons'
import { paletteTaskTitle } from './palette-task-search'
import common from './git-commit-dialog.style'
import switches from './daemon-settings-page.style'
import page from './automations-page.style'
import styles from './automation-dialog.style'

const Save = createButton(() => styles.save)
const Preset = createButton(() => styles.preset)
const Button = createButton(() => page.action)
const presets = ['hourly', 'daily', 'weekdays', 'weekly', 'cron', 'webhook'] as const
const days = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'] as const
export type AutomationCatalog = {
  projects: readonly Pick<Project, 'id' | 'name' | 'path'>[]
  projectlessRoot?: string | null
  sessions: readonly (Pick<AgentSession, 'id' | 'title' | 'auto_title' | 'detail_loaded'> & {
    messages: readonly unknown[]
    turns: readonly unknown[]
    provider_cursor?: unknown
  })[]
}

export function AutomationDialog({
  initial,
  id,
  client,
  webhook,
  catalog,
  save,
  close,
}: {
  initial: AutomationDraft
  client: WakuClient | undefined
  webhook?: ReactNode
  id: string | null
  catalog?: AutomationCatalog | null
  save(input: AutomationInput): Promise<void>
  close(): void
}) {
  const locale = useContext(DesktopLanguage)
  const [draft] = useState(() => proxy(initial))
  const view = useSnapshot(draft)
  const [advanced, setAdvanced] = useState(false)
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const saving = useRef(false)
  const [discover, setDiscover] = useState(false)
  const [models, setModels] = useState(new Map<ProviderKind, ProviderModel[]>())
  useEffect(() => {
    if (!client || !discover) return
    let active = true
    void discoverPickerModels(
      client,
      undefined,
      () => active,
      (provider, rows) => setModels((old) => new Map(old).set(provider, rows)),
    ).catch(() => {})
    return () => {
      active = false
    }
  }, [client, discover])
  const projects = catalog?.projects.filter((p) => !isProjectlessPath(p.path, catalog.projectlessRoot)) ?? []
  const tasks =
    catalog?.sessions.filter(
      (task) =>
        task.detail_loaded === false ||
        task.turns.length ||
        task.messages.length ||
        task.provider_cursor != null,
    ) ?? []
  function dismiss() {
    if (!saving.current) close()
  }
  async function submit() {
    if (saving.current) return
    const result = validateAutomation(draft, id, locale)
    if ('error' in result) return setError(result.error)
    saving.current = true
    setPending(true)
    setError('')
    try {
      await save(result.input)
      close()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
      saving.current = false
      setPending(false)
    }
  }
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  function row(label: string, children: ReactNode) {
    return (
      <div className={styles.row}>
        <span className={styles.label}>{label}</span>
        {children}
      </div>
    )
  }
  function field(
    key:
      | 'name'
      | 'prompt'
      | 'time'
      | 'cron'
      | 'timezone'
      | 'baseBranch'
      | 'precheck'
      | 'timeout'
      | 'graceMinutes',
    label: string,
    placeholder: string,
  ) {
    const props = {
      'aria-label': label,
      placeholder,
      value: view[key],
      readOnly: pending,
      onValueChange: (value: string) => {
        draft[key] = value
      },
    }
    return key === 'prompt' ? (
      <TextArea {...props} className={styles.prompt} />
    ) : (
      <Input {...props} autoFocus={key === 'name'} className={key === 'time' ? styles.clock : styles.field} />
    )
  }
  function toggle(key: 'enabled' | 'reuseSession', label: string) {
    return row(
      label,
      <button
        type="button"
        role="switch"
        aria-label={label}
        disabled={pending}
        aria-checked={view[key]}
        className={view[key] ? switches.on : switches.off}
        onClick={() => {
          draft[key] = !draft[key]
        }}
      >
        <span className={switches.thumb} />
      </button>,
    )
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={common.scrim} onClick={dismiss} />
        <AlertDialog.Popup
          className={styles.popup}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return
            if (event.key === 'Escape') dismiss()
            else if (
              event.key === 'Enter' &&
              event.metaKey &&
              !event.ctrlKey &&
              !event.shiftKey &&
              !event.altKey
            ) {
              if (!event.repeat) void submit()
            } else return
            event.preventDefault()
            event.stopPropagation()
          }}
        >
          <AlertDialog.Title className={styles.header}>
            {commandIcons.queue(15)}
            {t(id ? 'automations.edit_title' : 'automations.new_title')}
          </AlertDialog.Title>
          <div className={common.separator} />
          <div className={styles.fields}>
            {row(
              t('automations.field_name'),
              field('name', t('automations.field_name'), t('automations.name_placeholder')),
            )}
            {row(
              t('automations.field_prompt'),
              field('prompt', t('automations.field_prompt'), t('automations.prompt_placeholder')),
            )}
            {row(
              t('automations.field_schedule'),
              <div className={styles.schedule}>
                <div className={styles.segment}>
                  {presets.map((key) => (
                    <Preset
                      key={key}
                      aria-pressed={key === view.preset}
                      disabled={pending}
                      onClick={() => {
                        draft.preset = key
                      }}
                    >
                      {t(`automations.preset_${key}`)}
                    </Preset>
                  ))}
                </div>
                <div className={styles.row}>
                  {view.preset === 'webhook' &&
                    (webhook ?? <span className={page.secondary}>{t('automations.webhook_hint')}</span>)}
                  {view.preset === 'weekly' && (
                    <select
                      className={styles.field}
                      aria-label={t('automations.preset_weekly')}
                      value={String(view.dayOfWeek)}
                      disabled={pending}
                      onChange={(e) => {
                        draft.dayOfWeek = Number(e.target.value)
                      }}
                    >
                      {days.map((day, i) => (
                        <option key={day} value={String(i)}>
                          {t(`automations.weekday_${day}`)}
                        </option>
                      ))}
                    </select>
                  )}
                  {view.preset === 'cron'
                    ? field('cron', t('automations.field_cron'), '0 9 * * 1-5')
                    : view.preset !== 'webhook' && field('time', t('automations.field_time'), '09:00')}
                  {view.preset !== 'webhook' &&
                    field('timezone', t('automations.field_timezone'), t('automations.timezone_placeholder'))}
                </div>
              </div>,
            )}
            {row(
              t('automations.field_agent'),
              <>
                <select
                  className={styles.field}
                  aria-label={t('automations.field_agent')}
                  value={view.provider}
                  disabled={pending}
                  onChange={(e) => {
                    draft.provider = e.target.value as AutomationDraft['provider']
                    draft.model = ''
                  }}
                >
                  {Object.entries(providers).map(([key, provider]) => (
                    <option key={key} value={key}>
                      {provider.name}
                    </option>
                  ))}
                </select>
                <SettingsModelPicker
                  label={t('automations.field_model')}
                  title={
                    models.get(view.provider)?.find((row) => row.id === view.model)?.name ||
                    view.model ||
                    t('automations.model_default')
                  }
                  selected={JSON.stringify([view.provider, view.model])}
                  disabled={pending || !client}
                  onOpen={() => setDiscover(true)}
                  triggerClass={styles.field}
                  choices={(query) => automationModelChoices(models, view.provider, query, locale)}
                  change={({ target }) => {
                    draft.provider = target.provider
                    draft.model = target.model
                  }}
                />
              </>,
            )}
            {row(
              t('automations.field_project'),
              <select
                className={styles.field}
                aria-label={t('automations.field_project')}
                value={view.projectPath ?? ''}
                disabled={pending}
                onChange={(e) => {
                  draft.projectPath = e.target.value || null
                }}
              >
                <option value="">{t('automations.project_pick')}</option>
                {view.projectPath && !projects.some((p) => p.path === view.projectPath) && (
                  <option value={view.projectPath}>{view.projectPath}</option>
                )}
                {projects.map((p) => (
                  <option key={p.id} value={p.path}>
                    {p.name}
                  </option>
                ))}
              </select>,
            )}
            {row(
              t('automations.field_workspace'),
              <>
                <select
                  className={styles.field}
                  aria-label={t('automations.field_workspace')}
                  value={view.workspace}
                  disabled={pending}
                  onChange={(e) => {
                    draft.workspace = e.target.value as AutomationDraft['workspace']
                  }}
                >
                  {(['local', 'worktree', 'existing'] as const).map((key) => (
                    <option key={key} value={key}>
                      {t(`automations.workspace_${key}`)}
                    </option>
                  ))}
                </select>
                {view.workspace === 'worktree' &&
                  field('baseBranch', t('automations.field_base_branch'), 'main')}
                {view.workspace === 'existing' && (
                  <select
                    className={styles.field}
                    aria-label={t('automations.workspace_existing')}
                    value={view.sessionId ?? ''}
                    disabled={pending}
                    onChange={(e) => {
                      draft.sessionId = e.target.value || null
                    }}
                  >
                    <option value="">{t('automations.session_pick')}</option>
                    {view.sessionId && !tasks.some((task) => task.id === view.sessionId) && (
                      <option value={view.sessionId}>{t('automations.session_missing')}</option>
                    )}
                    {tasks.map((task) => (
                      <option key={task.id} value={task.id}>
                        {paletteTaskTitle(task)}
                      </option>
                    ))}
                  </select>
                )}
              </>,
            )}
            {toggle('enabled', t('automations.field_enabled'))}
            <Button aria-expanded={advanced} onClick={() => setAdvanced(!advanced)}>
              {t('automations.advanced')}
            </Button>
            {advanced && (
              <>
                {row(
                  t('automations.field_precheck'),
                  field('precheck', t('automations.field_precheck'), t('automations.precheck_placeholder')),
                )}
                {row(
                  t('automations.field_precheck_timeout'),
                  field('timeout', t('automations.field_precheck_timeout'), '60'),
                )}
                {row(
                  t('automations.field_grace'),
                  field('graceMinutes', t('automations.field_grace'), t('automations.grace_placeholder')),
                )}
                {toggle('reuseSession', t('automations.field_reuse'))}
              </>
            )}
          </div>
          {(error || !client) && (
            <div role="alert" className={common.error}>
              {error || t('automations.daemon_unreachable')}
            </div>
          )}
          <div className={styles.actions}>
            <Button disabled={pending} onClick={dismiss}>
              {t('automations.cancel')}
            </Button>
            <Save disabled={pending || !client} onClick={() => void submit()}>
              {appearanceIcons.passing(11)}
              {t(id ? 'automations.save' : 'automations.create')}
            </Save>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
