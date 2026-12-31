import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { AlertDialog, Tooltip, VirtualList } from 'one/ui'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { createButton } from 'onyxia/pandacss'
import type { Automation, AutomationRunStatus, ProviderKind, WakuClient } from '@waku/client'
import type { RemoteChatHost } from './remote-managed-chats'
import { automationDraft, triggerLabel, type AutomationDraft } from './automation-editor'
import { AutomationDialog, type AutomationCatalog } from './automation-dialog'
import {
  automationDetail,
  automationRunRows,
  detailOwner,
  type AutomationDetail,
  type AutomationSource,
  changeAutomation,
  nextAutomationRun,
  saveAutomation,
  scheduleRows,
  watchAutomations,
  type AutomationHost,
  type RunRow,
  type ScheduleRow,
} from './automations'
import { appearanceIcons as icons } from './appearance-icons'
import { commandIcons } from './command-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import { providers } from './sidebar-model-detail'
import { copyIdentifier } from './task-environment'
import { sidebarAge } from './sidebar-age'
import { paletteTaskTitle } from './palette-task-search'
import { useGitShortcuts } from './use-git-shortcuts'
import { useWorkspaceShortcutHint } from './desktop-shortcuts.macos'
import transcript from './transcript-view.style'
import common from './github-inbox-page.style'
import dialog from './git-commit-dialog.style'
import switches from './daemon-settings-page.style'
import form from './automation-dialog.style'
import styles from './automations-page.style'

const Tab = createButton(() => styles.tab)
const Button = createButton(() => styles.action)
const Row = createButton(() => styles.row)

export function createAutomationsView() {
  return proxy<{ tab: 'schedules' | 'runs'; query: string }>({ tab: 'schedules', query: '' })
}

type Props = {
  view: ReturnType<typeof createAutomationsView>
  client: WakuClient | null
  remotes: RemoteChatHost[]
  selectedPath?: string
  provider(): ProviderKind
  current(remote?: RemoteChatHost): boolean
  catalog(remote?: RemoteChatHost): AutomationCatalog | null | undefined
  openTask(remote: RemoteChatHost | undefined, id: string): void
  notify(message: string): void
  close(): void
}

type Source = AutomationSource & { remote?: RemoteChatHost }
type Edit = { owner: AutomationHost; draft: AutomationDraft; original?: Automation }

function useDocuments(props: Props) {
  const sources = useMemo(() => {
    const rows: Source[] = []
    if (props.client) rows.push({ key: 'local', identity: props.view, client: props.client })
    for (const remote of props.remotes)
      rows.push({ key: 'remote:' + remote.hostId, identity: remote.identity, client: remote.client, remote })
    return rows
  }, [props.client, props.remotes, props.view])
  const feeds = useRef(
    new Map<
      string,
      {
        client: WakuClient
        identity: object
        document?: AutomationHost
        failed: boolean
        stop(): void
      }
    >(),
  )
  const [revision, update] = useState(0)
  useLayoutEffect(() => {
    const active = feeds.current
    return () => {
      for (const feed of active.values()) feed.stop()
      active.clear()
    }
  }, [])
  useLayoutEffect(() => {
    const active = feeds.current
    for (const [key, feed] of active) {
      if (
        sources.some(
          (source) =>
            source.key === key && source.client === feed.client && source.identity === feed.identity,
        )
      )
        continue
      feed.stop()
      active.delete(key)
    }
    for (const { key, identity, client } of sources) {
      if (active.has(key)) continue
      const feed = {
        client,
        identity,
        failed: false,
        document: undefined as AutomationHost | undefined,
        stop: () => {},
      }
      active.set(key, feed)
      feed.stop = watchAutomations(
        { key, identity, client },
        (document) => {
          feed.failed = false
          feed.document = document ?? undefined
          update((value) => value + 1)
        },
        () => {
          feed.failed = true
          update((value) => value + 1)
        },
      )
    }
  }, [sources])
  const documents = useMemo(
    () =>
      sources.flatMap((source) => {
        const doc = feeds.current.get(source.key)?.document
        return doc?.client === source.client && doc.identity === source.identity ? [doc] : []
      }),
    [sources, revision],
  )
  function live(key: string) {
    const source = sources.find((s) => s.key === key)
    const doc = feeds.current.get(key)?.document
    return source &&
      doc?.client === source.client &&
      doc.identity === source.identity &&
      props.current(source.remote)
      ? doc
      : undefined
  }
  return {
    documents,
    live,
    remote: (key: string) => sources.find((source) => source.key === key)?.remote,
    failed: sources.some((source) => feeds.current.get(source.key)?.failed),
  }
}

export function AutomationsSidebar({ open, toggle }: { open: boolean; toggle(): void }) {
  const label = desktopText(useContext(DesktopLanguage), 'sidebar.automations')
  const hint = useWorkspaceShortcutHint('toggleAutomations')
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.sidebar}
        aria-label={label}
        aria-current={open ? 'page' : undefined}
        onClick={toggle}
      >
        {icons.automations(14)}
      </Tooltip.Trigger>
      <Tooltip.Popup className={transcript.tooltip} side="top">
        {label}
        {hint && ' ' + hint}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

const statuses = {
  pending: ['pending', commandIcons.queue, styles.secondary],
  running: ['running', icons.ahead, styles.accent],
  completed: ['completed', icons.passing, styles.success],
  failed: ['failed', icons.failing, styles.danger],
  skippedPrecheck: ['precheck', icons.running, styles.warning],
  skippedMissed: ['missed', commandIcons.queue, styles.warning],
  skippedUnavailable: ['unavailable', icons.running, styles.warning],
} as const

function Webhook({
  host,
  automation,
  current,
  compact,
}: {
  compact?: boolean
  host: AutomationHost
  automation: Automation
  current(): boolean
}) {
  const locale = useContext(DesktopLanguage)
  const [copied, setCopied] = useState(false)
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1800)
    return () => clearTimeout(timer)
  }, [copied])
  const url =
    host.client.httpOrigin +
    '/automations/' +
    encodeURIComponent(automation.id) +
    '/trigger?key=' +
    encodeURIComponent(automation.webhookSecret!)
  return (
    <div className={styles.line}>
      {!compact && <span className={styles.label}>{desktopText(locale, 'automations.field_webhook')}</span>}
      <Button
        aria-label={desktopText(locale, copied ? 'common.copied' : 'automations.field_webhook')}
        onClick={async () => {
          if (!current()) return
          const ok = await copyIdentifier(url)
          setCopied(ok)
          setFailed(!ok)
        }}
      >
        <span className={styles.webhook}>{url}</span>
        {(copied ? icons.passing : icons.copy)(11)}
      </Button>
      {failed && <span role="alert">Could not copy to clipboard.</span>}
    </div>
  )
}

export function AutomationsPage(props: Props) {
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const { documents, live, remote, failed } = useDocuments(props)
  const shortcuts = useGitShortcuts('AutomationsPage', props.client)
  const { tab, query } = useSnapshot(props.view)
  const [detail, setDetail] = useState<AutomationDetail>()
  const [edit, setEdit] = useState<Edit>()
  const [remove, setRemove] = useState<ScheduleRow>()
  const [now, setNow] = useState(Date.now)
  const filter = useRef<HTMLInputElement>(null)
  const busy = useRef(false)
  const [pending, setPending] = useState(false)
  const schedules = useMemo(
    () => (!detail && tab === 'schedules' ? scheduleRows(documents, query) : []),
    [documents, detail, tab, query],
  )
  const runs = useMemo(() => {
    if (!detail) return tab === 'runs' ? automationRunRows(documents, query, locale) : []
    const host = detailOwner(documents, detail)
    if (!host) return []
    const name = host.state.automations.find((a) => a.id === detail.id)?.name ?? ''
    return host.state.runs.filter((run) => run.automationId === detail.id).map((run) => ({ host, name, run }))
  }, [documents, detail, query, locale, tab])
  const multiple = documents.some((doc) => doc.key !== 'local' && doc.state.automations.length)
  const local = documents.find((doc) => doc.key === 'local')
  const owner = detail && detailOwner(documents, detail)
  const selected = owner?.state.automations.find((a) => a.id === detail?.id)
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30000)
    return () => clearInterval(timer)
  }, [])
  useLayoutEffect(() => {
    if (!edit && !remove) filter.current?.focus()
  }, [edit, remove, detail])
  const unavailable = t('automations.daemon_unreachable')
  async function act(row: ScheduleRow, action: Parameters<typeof changeAutomation>[1]) {
    if (busy.current) return
    busy.current = true
    setPending(true)
    try {
      await changeAutomation(row, action, live, locale)
      if (action === 'remove') setDetail(undefined)
    } catch (cause) {
      props.notify(
        desktopText(locale, 'automations.command_failed', {
          error: cause instanceof Error ? cause.message : String(cause),
        }),
      )
    } finally {
      busy.current = false
      setPending(false)
      setRemove(undefined)
    }
  }
  function start(owner: AutomationHost, original?: Automation) {
    if (live(owner.key) !== owner) return props.notify(unavailable)
    setEdit({
      owner,
      original,
      draft: automationDraft(props.provider(), props.selectedPath ?? null, original),
    })
  }
  function status(value: AutomationRunStatus | null, iconOnly = false) {
    const badge = value && statuses[value]
    const label = badge ? t(`automations.status_${badge[0]}`) : t('automations.last_run_never')
    return (
      <>
        <span className={badge?.[2] ?? styles.secondary} role="img" aria-label={label}>
          {(badge?.[1] ?? icons.running)(12)}
        </span>
        {!iconOnly && label}
      </>
    )
  }
  function last(a: Automation) {
    return (
      <span className={styles.last}>
        {status(a.lastRunStatus)}
        {a.lastRunAt != null && ' · ' + sidebarAge(a.lastRunAt * 1000, now, locale)}
      </span>
    )
  }
  function hostName(host: AutomationHost) {
    return host.key === 'local'
      ? t('automations.host_local')
      : remote(host.key)?.name || t('automations.host_remote')
  }
  function empty(title: string, hint: string) {
    return (
      <div className={styles.empty}>
        <span className={styles.title}>{title}</span>
        <span className={styles.secondary}>{hint}</span>
      </div>
    )
  }
  function scheduleRow(row: ScheduleRow) {
    const { host, automation: a } = row
    return (
      <div className={styles.schedule}>
        <button
          type="button"
          role="switch"
          aria-label={a.name}
          aria-checked={a.enabled}
          disabled={pending}
          className={a.enabled ? switches.on : switches.off}
          onClick={() => void act(row, a.enabled ? 'pause' : 'resume')}
        >
          <span className={switches.thumb} />
        </button>
        <Row onClick={() => setDetail(automationDetail(host, a.id))}>
          <span className={styles.name}>{a.name}</span>
          <span className={styles.trigger}>{triggerLabel(a, locale)}</span>
          <span className={styles.next}>{nextAutomationRun(a, now, locale)}</span>
          {last(a)}
          <span className={styles.grow}>{providers[a.provider].name}</span>
          {multiple && <span className={styles.host}>{hostName(host)}</span>}
        </Row>
      </div>
    )
  }
  function runRow({ host, name, run }: RunRow) {
    const { sessionId, finishedAt, startedAt } = run
    const text =
      run.error ??
      run.precheck?.detail ??
      (run.refusalCount > 0
        ? desktopText(locale, 'automations.refusal_count', { count: run.refusalCount + 1 })
        : '—')
    return (
      <div className={styles.line}>
        <Row onClick={() => setDetail(automationDetail(host, run.automationId))}>
          {status(run.status, !detail)}
          {!detail && <span className={styles.runName}>{name}</span>}
          <span className={styles.when}>{sidebarAge(run.scheduledFor * 1000, now, locale)}</span>
          <span className={styles.next}>
            {detail
              ? startedAt != null && finishedAt != null
                ? Math.max(0, finishedAt - startedAt) + 's'
                : '—'
              : t(`automations.trigger_${run.trigger}`)}
          </span>
          <span className={styles.grow}>{text}</span>
        </Row>
        {sessionId && (
          <Button
            onClick={() => {
              if (live(host.key)?.connection !== host.connection) return props.notify(unavailable)
              props.openTask(remote(host.key), sessionId)
            }}
          >
            {icons.arrowRight(10)}
            {t('automations.open_task')}
          </Button>
        )}
      </div>
    )
  }
  function history(rows: RunRow[]) {
    return (
      <VirtualList
        items={rows}
        estimatedRowHeight={34}
        style={{ flex: 1, minHeight: 0 }}
        itemKey={(row) => row.host.key + ':' + row.run.id}
        renderItem={runRow}
      />
    )
  }
  function overview(host: AutomationHost, a: Automation) {
    const row = { host, automation: a }
    const task =
      a.sessionId && props.catalog(remote(host.key))?.sessions.find((task) => task.id === a.sessionId)
    const workspace =
      t(`automations.workspace_${a.workspace}`) +
      (a.workspace === 'worktree'
        ? ' · ' + (a.baseBranch ?? 'main')
        : a.workspace === 'existing'
          ? ' · ' + (task ? paletteTaskTitle(task) : t('automations.session_missing'))
          : '')
    const fields = [
      ['schedule', triggerLabel(a, locale)],
      ['next_run', nextAutomationRun(a, now, locale)],
      ['last_run', last(a)],
      ['agent', providers[a.provider].name + (a.model ? ' · ' + a.model : '')],
      ['project', a.projectPath],
      ['workspace', workspace],
      ['host', hostName(host)],
      ['precheck', a.precheck?.command],
      [
        'grace',
        a.missedRunGraceMinutes != null
          ? desktopText(locale, 'automations.grace_value', { count: a.missedRunGraceMinutes })
          : null,
      ],
    ] as const
    return (
      <>
        <div className={styles.detail}>
          <div className={styles.line}>
            <span className={styles.title}>{a.name}</span>
            <span className={styles.grow}>{t(a.enabled ? 'automations.enabled' : 'automations.paused')}</span>
            <Button disabled={pending} onClick={() => void act(row, 'run')}>
              {icons.run(11)}
              {t('automations.run_now')}
            </Button>
            <Button disabled={pending} onClick={() => start(host, a)}>
              {icons.edit(11)}
              {t('automations.edit')}
            </Button>
            <Button disabled={pending} onClick={() => void act(row, a.enabled ? 'pause' : 'resume')}>
              {(a.enabled ? icons.stop : icons.run)(11)}
              {t(a.enabled ? 'automations.pause' : 'automations.resume')}
            </Button>
            <Button disabled={pending} onClick={() => setRemove(row)}>
              {commandIcons.trash(11)}
              {t('automations.delete')}
            </Button>
          </div>
          {fields.map(
            ([key, value]) =>
              value != null && (
                <div className={styles.line} key={key}>
                  <span className={styles.label}>{t(`automations.field_${key}`)}</span>
                  {value}
                </div>
              ),
          )}
          {a.webhookSecret && (
            <Webhook key={a.id} host={host} automation={a} current={() => live(host.key) === host} />
          )}
          <div className={styles.prompt}>{a.prompt}</div>
          <span className={styles.title}>{t('automations.runs_heading')}</span>
        </div>
        {history(runs)}
      </>
    )
  }
  const noMatch = empty(t('automations.no_match'), t('automations.no_match_hint'))
  return (
    <section
      className={common.page}
      aria-label={t('automations.title')}
      onBlur={shortcuts.reset}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing || edit || remove) return
        const action = shortcuts.match(event, false, event.target === filter.current)
        if (action === 'schedules' || action === 'runs') props.view.tab = action
        else if (event.key === 'Escape') {
          if (detail) setDetail(undefined)
          else props.close()
        } else return
        event.preventDefault()
        event.stopPropagation()
      }}
    >
      <div className={common.header}>
        {detail ? (
          <button type="button" className={styles.breadcrumb} onClick={() => setDetail(undefined)}>
            {t('automations.title')}
          </button>
        ) : (
          t('automations.title')
        )}
        {!detail && (
          <div className={styles.tabs}>
            {(['schedules', 'runs'] as const).map((key) => (
              <Tab
                key={key}
                aria-pressed={key === tab}
                onClick={() => {
                  props.view.tab = key
                }}
              >
                {t(`automations.tab_${key}`)}
              </Tab>
            ))}
          </div>
        )}
        <span className={styles.grow} />
        <input
          ref={filter}
          className={common.filter}
          value={query}
          aria-label={t('automations.search')}
          placeholder={t('automations.search_placeholder')}
          onChange={(e) => {
            props.view.query = e.target.value
          }}
        />
        <Button disabled={!local || pending} onClick={() => local && start(local)}>
          {commandIcons.plus(11)}
          {t('automations.new')}
        </Button>
      </div>
      <div className={styles.body}>
        {failed && (
          <div role="alert" className={styles.danger}>
            {unavailable}
          </div>
        )}
        {detail ? (
          owner && selected ? (
            overview(owner, selected)
          ) : (
            empty(
              owner ? t('automations.detail_gone') : unavailable,
              owner ? t('automations.detail_gone_hint') : '',
            )
          )
        ) : tab === 'runs' ? (
          runs.length ? (
            history(runs)
          ) : query.trim() ? (
            noMatch
          ) : (
            empty(t('automations.runs_empty_title'), t('automations.runs_empty_hint'))
          )
        ) : schedules.length ? (
          <VirtualList
            items={schedules}
            estimatedRowHeight={44}
            style={{ flex: 1, minHeight: 0 }}
            itemKey={(row) => row.host.key + ':' + row.automation.id}
            renderItem={scheduleRow}
          />
        ) : query.trim() ? (
          noMatch
        ) : (
          empty(t('automations.empty_title'), t('automations.empty_hint'))
        )}
      </div>
      {edit && (
        <AutomationDialog
          initial={edit.draft}
          id={edit.original?.id ?? null}
          client={live(edit.owner.key)?.connection === edit.owner.connection ? edit.owner.client : undefined}
          webhook={
            edit.original?.webhookSecret && live(edit.owner.key)?.connection === edit.owner.connection ? (
              <Webhook
                compact
                host={edit.owner}
                automation={edit.original}
                current={() => live(edit.owner.key)?.connection === edit.owner.connection}
              />
            ) : undefined
          }
          catalog={
            live(edit.owner.key)?.connection === edit.owner.connection
              ? props.catalog(remote(edit.owner.key))
              : undefined
          }
          save={async (input) => {
            const current = live(edit.owner.key)
            if (current?.connection !== edit.owner.connection) throw new Error(unavailable)
            await saveAutomation(edit.owner, edit.original, input, current, locale)
          }}
          close={() => setEdit(undefined)}
        />
      )}
      {remove && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open && !pending) setRemove(undefined)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop
              className={dialog.scrim}
              onClick={() => {
                if (!pending) setRemove(undefined)
              }}
            />
            <AlertDialog.Popup className={form.popup}>
              <AlertDialog.Title className={form.header}>
                {desktopText(locale, 'automations.confirm_delete', { name: remove.automation.name })}
              </AlertDialog.Title>
              <AlertDialog.Description className={form.fields}>
                {t('automations.confirm_delete_detail')}
              </AlertDialog.Description>
              <div className={form.actions}>
                <Button disabled={pending} onClick={() => setRemove(undefined)}>
                  {t('common.cancel')}
                </Button>
                <Button disabled={pending} onClick={() => void act(remove, 'remove')}>
                  {t('common.delete')}
                </Button>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </section>
  )
}
