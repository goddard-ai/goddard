import type { CustomCommand, CustomCommandIcon, WakuClient } from '@waku/client'
import { Input, TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { commandIcons } from './command-icons'
import { desktopText, type DesktopLocale } from './desktop-language'
import {
  commandSettings,
  commandLabel,
  changeCustomCommand,
  loadCustomCommands,
} from './custom-commands'
import styles from './custom-commands-page.style'

const icons: CustomCommandIcon[] = [
  'terminal',
  'command',
  'zap',
  'wrench',
  'gauge',
  'package',
  'git_branch',
  'git_hub',
  'folder',
  'file',
  'search',
  'globe',
  'server',
  'cloud_upload',
  'download',
  'bot',
  'sparkle',
  'star',
  'target',
  'queue',
  'compose',
  'chart',
  'refresh',
  'archive',
  'bug',
  'languages',
  'database',
  'circle_check',
  'beaker',
  'git_merge',
  'eye',
  'pencil',
  'folder_search',
  'file_text',
  'lock',
  'fork',
  'brain',
]

type Edit = { fromPalette?: boolean; original: CustomCommand | null; draft: CustomCommand }

function newCommand(): Edit {
  return {
    original: null,
    draft: {
      id: crypto.randomUUID(),
      icon: 'terminal',
      script: '',
      close_on_success: false,
    },
  }
}

const Action = createButton(() => styles.action)

export function CommandIcon({ name, size = 15 }: { name: keyof typeof commandIcons; size?: number }) {
  return <span className={styles.icon}>{commandIcons[name](size)}</span>
}

export function useCommandSettings(
  client: WakuClient | null,
  locale: DesktopLocale,
  query: string,
  close?: () => void,
) {
  const [commands, setCommands] = useState<CustomCommand[] | null>(null)
  const [edit, setEdit] = useState<Edit | null>(() =>
    close ? { ...newCommand(), fromPalette: true } : null,
  )

  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const generation = useRef(0)
  const busy = useRef(false)
  const owner = useRef(client)

  function report(cause: unknown) {
    setError(cause instanceof Error ? cause.message : 'Could not update custom commands.')
  }

  async function refresh() {
    if (!client) return
    const request = ++generation.current
    setError(null)
    setPending(true)
    try {
      const items = await loadCustomCommands(client)
      if (request === generation.current) setCommands(items)
    } catch (cause) {
      if (request === generation.current) report(cause)
    } finally {
      if (request === generation.current) setPending(false)
    }
  }
  useEffect(() => {
    busy.current = false
    setCommands(null)
    if (owner.current !== client) setEdit(null)
    owner.current = client
    setPending(false)
    setError(null)
    void refresh()
    return () => {
      generation.current++
    }
  }, [client])

  function update(fields: Partial<CustomCommand>) {
    setEdit((state) => state && { ...state, draft: { ...state.draft, ...fields } })
  }

  async function save(draft: CustomCommand | null, original: CustomCommand | null) {
    if (busy.current || !client?.connected || owner.current !== client) return
    if (draft && !draft.script.trim()) {
      setError(desktopText(locale, 'commands.script_required'))
      return
    }
    busy.current = true
    setPending(true)
    setError(null)
    const request = ++generation.current
    const current = () => request === generation.current
    const normalized = draft && {
      ...draft,
      script: draft.script.trimEnd(),
      name: draft.name?.trim() || null,
      shell: draft.shell?.trim() || null,
    }
    try {
      const next = await changeCustomCommand(client, normalized, original, current)
      if (!current()) return
      setCommands(next)
      setEdit(null)
      if (draft && !original && edit?.fromPalette) close?.()
    } catch (cause) {
      if (current()) report(cause)
    } finally {
      if (current()) {
        busy.current = false
        setPending(false)
      }
    }
  }

  return {
    ...commandSettings(locale, query, commands ?? []),
    loaded: commands !== null,
    edit,
    setEdit(next: Edit | null) {
      if (!next && error) void refresh()
      setError(null)
      setEdit(next)
    },
    update,
    pending,
    error,
    save,
    refresh,
  }
}

type Props = ReturnType<typeof useCommandSettings> & { locale: DesktopLocale }

function CommandEditor({ locale, edit, pending, update, save, cancel }: Props & { cancel: () => void }) {
  if (!edit) return null
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const { draft, original } = edit
  return (
    <div className={styles.fields}>
      <label className={styles.field}>
        {t('commands.name')}
        <span className={styles.hint}>{t('commands.name_description')}</span>
        <Input
          autoFocus
          readOnly={pending}
          placeholder={t('commands.name_placeholder')}
          value={draft.name ?? ''}
          onValueChange={(name) => update({ name })}
        />
      </label>
      <label className={styles.field}>
        {t('commands.icon')}
        <span className={styles.hint}>{t('commands.icon_description')}</span>
        <span className={styles.row}>
          <CommandIcon name={draft.icon} />
          <select
            disabled={pending}
            value={draft.icon}
            onChange={(event) => {
              const icon = icons.find((item) => item === event.target.value)
              if (icon) update({ icon })
            }}
          >
            {icons.map((icon) => (
              <option key={icon} value={icon}>
                {icon.replaceAll('_', ' ')}
              </option>
            ))}
          </select>
        </span>
      </label>
      <label className={styles.field}>
        {t('commands.shell')}
        <span className={styles.hint}>{t('commands.shell_description')}</span>
        <Input
          readOnly={pending}
          placeholder={t('commands.shell_placeholder')}
          value={draft.shell ?? ''}
          onValueChange={(shell) => update({ shell })}
        />
      </label>
      <label className={styles.field}>
        {t('commands.script')}
        <span className={styles.hint}>{t('commands.script_description')}</span>
        <TextArea
          readOnly={pending}
          placeholder={t('commands.script_placeholder')}
          className={styles.script}
          value={draft.script}
          onValueChange={(script) => update({ script })}
        />
      </label>
      <label className={styles.row}>
        <span className={styles.field}>
          {t('commands.close_on_success')}
          <span className={styles.hint}>{t('commands.close_on_success_description')}</span>
        </span>
        <input
          type="checkbox"
          disabled={pending}
          checked={draft.close_on_success}
          onChange={(event) => update({ close_on_success: event.target.checked })}
        />
      </label>
      <div className={styles.actions}>
        <Action disabled={pending} onClick={cancel}>
          {t('commands.cancel')}
        </Action>
        <Action disabled={pending} onClick={() => void save(draft, original)}>
          {t('commands.save')}
        </Action>
      </div>
    </div>
  )
}

export function CommandSettingsPage(props: Props) {
  const { locale, header, rows, edit, setEdit, searching, pending, loaded, error, refresh, save } = props
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const editor = (
    <section className={styles.editor} key="editor">
      <strong>{t(edit?.original ? 'commands.edit_command' : 'commands.new_command')}</strong>
      <CommandEditor {...props} cancel={() => setEdit(null)} />
    </section>
  )
  return (
    <div className={styles.list}>
      {header && (
        <section className={styles.card}>
          <CommandIcon name="slash" />
          <div className={styles.field}>
            {t('commands.title')}
            <span className={styles.hint}>{t('commands.description')}</span>
          </div>
        </section>
      )}
      {error && (
        <div role="alert">
          {error}
          {!edit && (
            <Action disabled={pending} onClick={() => void refresh()}>
              {t('common.retry')}
            </Action>
          )}
        </div>
      )}
      {!searching && edit ? (
        editor
      ) : (
        <>
          {!searching && (
            <button
              type="button"
              className={styles.add}
              disabled={pending || !loaded}
              onClick={() => setEdit(newCommand())}
            >
              <CommandIcon name="plus" size={14} />
              {t('commands.new_command')}
            </button>
          )}
          {!searching && loaded && !rows.length && (
            <div className={styles.empty}>
              {t('commands.empty')}
              <span className={styles.hint}>{t('commands.empty_description')}</span>
            </div>
          )}
          {rows.map((command) =>
            edit?.original?.id === command.id ? (
              editor
            ) : (
              <section className={styles.card} key={command.id}>
                <CommandIcon name={command.icon} />
                <div className={styles.info}>
                  <div className={styles.row}>
                    <span className={styles.label}>{commandLabel(command)}</span>
                    {command.created_by_task && (
                      <span className={styles.badge}>{t('commands.agent_badge')}</span>
                    )}
                  </div>
                  <div className={styles.preview}>{command.script}</div>
                </div>
                <Action
                  aria-label={t('commands.edit') + ' ' + commandLabel(command)}
                  disabled={pending}
                  onClick={() => setEdit({ original: command, draft: command })}
                >
                  <CommandIcon name="pencil" />
                </Action>
                <Action
                  aria-label={t('commands.delete') + ' ' + commandLabel(command)}
                  disabled={pending}
                  onClick={() => void save(null, command)}
                >
                  <CommandIcon name="trash" />
                </Action>
              </section>
            ),
          )}
        </>
      )}
    </div>
  )
}
