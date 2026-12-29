import type { VirtualListHandle } from 'one'
import { createButton } from 'onyxia/pandacss'
import { Input, Menu, VirtualList } from 'one/ui'
import { useEffect, useMemo, useRef, useState } from 'react'
import {
  archivedCatalog,
  filterArchive,
  searchArchive,
  type ArchivedRow,
  type ArchiveSource,
} from './archived-settings'
import { desktopText, type DesktopLocale } from './desktop-language'
import type { ProjectName } from './project-display-names'
import { sidebarAge } from './sidebar-age'
import { PickerIcon } from './picker-icon'
import { GitActionIcon } from './git-action-icon'
import menu from './desktop-home.style'
import styles from './archived-settings-page.style'

const ArchiveAction = createButton(() => styles.button)

export type ArchivedSettings = {
  sources: ArchiveSource[]
  projectName: ProjectName
  working: boolean
  change(row: ArchivedRow, action: 'restore' | 'remove'): Promise<void>
}

export function ArchivedSettingsPage({
  archive,
  locale,
}: {
  archive: ArchivedSettings
  locale: DesktopLocale
}) {
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const [text, setText] = useState('')
  const [filter, setFilter] = useState('')
  const [retry, setRetry] = useState(0)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)
  const catalog = useMemo(
    () => archivedCatalog(archive.sources, archive.projectName),
    [archive.sources, archive.projectName],
  )
  const project = catalog.projects.has(filter) ? filter : ''
  useEffect(() => {
    if (filter && !project) setFilter('')
  }, [filter, project])
  const rows = useMemo(
    () => (project ? catalog.rows.filter((row) => row.project === project) : catalog.rows),
    [catalog, project],
  )
  const query = text.trim().toLowerCase()
  const [result, setResult] = useState<
    { rows: ArchivedRow[]; query: string } & Awaited<ReturnType<typeof searchArchive>>
  >()
  useEffect(() => {
    if (!query || !rows.length) return
    let active = true
    const timer = setTimeout(() => {
      void searchArchive(rows, query).then((value) => {
        if (active) setResult({ rows, query, ...value })
      })
    }, 90)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [query, rows, retry])
  const matches = result?.rows === rows && result.query === query ? result : undefined
  const visible = useMemo(() => filterArchive(rows, query, matches?.hits), [rows, query, matches])
  async function change(row: ArchivedRow, action: 'restore' | 'remove') {
    if (pending.current || archive.working || !row.source.current()) return
    pending.current = true
    setBusy(true)
    setError('')
    try {
      await archive.change(row, action)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : t('sidebar.status_failed'))
    } finally {
      pending.current = false
      setBusy(false)
    }
  }
  const list = useRef<VirtualListHandle>(null)
  const buttons = useRef(new Map<string, HTMLButtonElement>())
  const focusTarget = useRef<string | null>(null)
  useEffect(() => {
    focusTarget.current = null
  }, [visible])
  function actionProps(index: number, action: 'restore' | 'remove') {
    const id = action + visible[index]!.key
    return {
      ref(button: HTMLButtonElement | null) {
        if (!button) {
          buttons.current.delete(id)
          return
        }
        buttons.current.set(id, button)
        if (focusTarget.current === id) {
          focusTarget.current = null
          button.focus()
        }
      },
      onKeyDown(event: React.KeyboardEvent<HTMLButtonElement>) {
        if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return
        const next =
          event.key === 'ArrowUp'
            ? index - 1
            : event.key === 'ArrowDown'
              ? index + 1
              : event.key === 'Home'
                ? 0
                : event.key === 'End'
                  ? visible.length - 1
                  : null
        if (next === null || !visible[next]) return
        event.preventDefault()
        event.stopPropagation()
        const target = action + visible[next].key
        const button = buttons.current.get(target)
        focusTarget.current = button ? null : target
        list.current?.scrollToIndex({ index: next, animated: false, viewPosition: 0.5 })
        button?.focus()
      },
    }
  }
  function display(row: ArchivedRow, position: number) {
    const match = matches?.hits.get(row.key)
    const index = match?.snippet.toLowerCase().indexOf(query) ?? -1
    const age = sidebarAge(row.task.updated_at * 1000, Date.now(), locale)
    const landed = row.task.landed_at != null
    return (
      <div className={styles.row}>
        <div className={styles.text}>
          <div className={styles.title}>{row.title}</div>
          <div className={styles.detail}>
            {landed && <GitActionIcon name="check" size={11} />}
            <span className={styles.line}>
              {[row.name, age, landed && t('settings.archived_landed')].filter(Boolean).join(' · ')}
            </span>
          </div>
          {match && (
            <div className={styles.detail}>
              <span className={styles.line}>
                {t(match.source === 'user' ? 'command_palette.you' : 'command_palette.agent')}
                {': '}
                {index < 0 ? (
                  match.snippet
                ) : (
                  <>
                    {match.snippet.slice(0, index)}
                    <span className={styles.match}>
                      {match.snippet.slice(index, index + query.length)}
                    </span>
                    {match.snippet.slice(index + query.length)}
                  </>
                )}
              </span>
            </div>
          )}
        </div>
        <div className={styles.actions}>
          <ArchiveAction
            {...actionProps(position, 'restore')}
            type="button"
            disabled={busy || archive.working}
            aria-label={t('common.unarchive') + ' ' + row.title}
            onClick={() => void change(row, 'restore')}
          >
            {t('common.unarchive')}
          </ArchiveAction>
          <ArchiveAction
            {...actionProps(position, 'remove')}
            type="button"
            data-remove=""
            disabled={busy || archive.working}
            aria-label={t('common.remove') + ' ' + row.title}
            onClick={() => void change(row, 'remove')}
          >
            {t('common.remove')}
          </ArchiveAction>
        </div>
      </div>
    )
  }
  const all = t('settings.archived_all_projects')
  return (
    <div className={styles.page}>
      {t('settings.archived_description')}
      {error && <div role="alert">{error}</div>}
      {!catalog.rows.length ? (
        <div className={styles.empty}>{t('settings.archived_empty')}</div>
      ) : (
        <>
          <div className={styles.toolbar}>
            <div className={styles.search}>
              <PickerIcon icon="search" size={13} />
              <Input
                className={styles.input}
                value={text}
                onValueChange={setText}
                aria-label={t('settings.archived_search')}
                placeholder={t('settings.archived_search')}
              />
            </div>
            {(catalog.projects.size > 1 || project) && (
              <Menu.Root>
                <Menu.Trigger className={styles.selector}>
                  <PickerIcon icon="folder" />
                  <span className={styles.line}>{catalog.projects.get(project) ?? all}</span>
                </Menu.Trigger>
                <Menu.Popup className={menu.taskMenu}>
                  {Array.from(new Map([['', all], ...catalog.projects])).map(([id, label]) => (
                    <Menu.Item key={id} className={menu.taskMenuItem} onClick={() => setFilter(id)}>
                      {label}
                      {project === id && <PickerIcon icon="check" />}
                    </Menu.Item>
                  ))}
                </Menu.Popup>
              </Menu.Root>
            )}
          </div>
          {matches?.failed && (
            <button
              type="button"
              className={styles.button}
              onClick={() => {
                setResult(undefined)
                setRetry((n) => n + 1)
              }}
            >
              {t('common.retry')}
            </button>
          )}
          {visible.length ? (
            <div className={styles.list}>
              <VirtualList
                ref={list}
                key={JSON.stringify([project, query])}
                items={visible}
                itemKey={(row) => row.key}
                estimatedRowHeight={50}
                style={{ flex: 1, minHeight: 0 }}
                renderItem={display}
              />
            </div>
          ) : (
            <div className={styles.empty}>
              {t(query && !matches ? 'settings.archived_searching' : 'settings.archived_no_match')}
            </div>
          )}
        </>
      )}
    </div>
  )
}
