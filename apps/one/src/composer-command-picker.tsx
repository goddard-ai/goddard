import { DesktopLanguage, desktopText } from './desktop-language'
import { useContext, useEffect, useMemo, useRef, useState, type RefObject } from 'react'
import type { SlashCommand, WakuClient } from '@waku/client'
import { discoverTaskCommands } from './command-submission'
import {
  commandKey,
  commandMatches,
  commandTrigger,
  insertCommand,
  managedCommands,
} from './composer-commands'
import type { CompactTarget } from './compact-context'
import styles from './composer-command-picker.style'

const labels = {
  Waku: 'goddard',
  Builtin: 'built-in',
  Skill: 'skill',
  Project: 'project',
  User: 'user',
}
function commandName(name: string, query: string) {
  const source = name.toLowerCase()
  const needle = query.toLowerCase()
  const contiguous = source.indexOf(needle)
  let next = 0
  return Array.from(name, (letter, index) => {
    const match =
      contiguous >= 0
        ? index >= contiguous && index < contiguous + needle.length
        : next < needle.length && letter.toLowerCase() === needle[next]
    if (!match) return letter
    next++
    return (
      <span key={index} className={styles.match}>
        {letter}
      </span>
    )
  })
}

export function useCommandPicker(
  target: CompactTarget | null,
  input: RefObject<HTMLElement | null>,
  text: string,
  accept: (command: SlashCommand, replacement: { text: string; cursor: number }) => void,
  role?: import('./managed-chats').ChatRole,
  offerCounsel = false,
  sideChat = false,
) {
  const locale = useContext(DesktopLanguage)
  const [focused, setFocused] = useState(false)
  const [selection, setSelection] = useState<{ text: string; cursor: number } | null>(null)
  const [highlight, setHighlight] = useState(0)
  const [dismissed, setDismissed] = useState(false)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  function trackCursor() {
    const field = input.current as HTMLTextAreaElement | null
    if (!field || typeof field.value !== 'string') return
    setSelection({ text: field.value, cursor: field.selectionStart ?? field.value.length })
  }
  const trigger =
    focused && (target || role)
      ? commandTrigger(text, selection?.text === text ? selection.cursor : text.length)
      : null
  const scope =
    target && trigger ? JSON.stringify([target.task.id, target.task.provider, target.cwd]) : null
  const [catalog, setCatalog] = useState<{
    scope: string
    client: WakuClient
    commands: SlashCommand[]
  } | null>(null)
  useEffect(() => {
    setHighlight(0)
    setDismissed(false)
  }, [scope, trigger?.start, trigger?.query])
  useEffect(() => {
    setCatalog(null)
    if (!scope || !target || !target.current()) return
    let active = true
    const apply = (commands: SlashCommand[]) => {
      if (active && target.current()) setCatalog({ scope, client: target.client, commands })
    }
    void discoverTaskCommands(target.client, target.task, target.cwd).then(apply, () => apply([]))
    return () => {
      active = false
    }
  }, [scope, target?.client])
  const discovered =
    catalog && catalog.scope === scope && catalog.client === target?.client
      ? catalog.commands
      : null

  // Private managed chats can lack a public project path for command discovery.
  const commands = useMemo(
    () =>
      role
        ? managedCommands(
            discovered ?? [],
            desktopText(
              locale,
              role === 'boss' ? 'commands.clear_description' : 'commands.clear_counsel_description',
            ),
            offerCounsel ? desktopText(locale, 'counsel.command_description') : undefined,
          )
        : discovered,
    [role, discovered, locale, offerCounsel],
  )
  const matches = useMemo(
    () => (trigger ? commandMatches(commands ?? [], trigger.query, !!target?.draft, sideChat) : []),
    [commands, trigger?.query, target?.draft, sideChat],
  )
  const index = Math.min(highlight, Math.max(0, matches.length - 1))
  const visible = !!trigger && !dismissed && (!commands || !!matches.length)
  useEffect(() => {
    if (visible) rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [visible, index, matches])
  function choose(command: SlashCommand) {
    if (!trigger || (target ? !target.current() : !role)) return
    setDismissed(true)
    accept(command, insertCommand(text, trigger, command.name))
  }
  function handleKey(
    event: Pick<
      KeyboardEvent,
      | 'key'
      | 'metaKey'
      | 'ctrlKey'
      | 'altKey'
      | 'shiftKey'
      | 'preventDefault'
      | 'stopPropagation'
      | 'repeat'
    > & { nativeEvent: { isComposing?: boolean } },
  ) {
    if (
      !visible ||
      event.nativeEvent.isComposing ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey ||
      event.shiftKey
    )
      return false
    const action = commandKey(event.key, index, matches.length)
    if (action === null) return false
    event.preventDefault()
    event.stopPropagation()
    if (typeof action === 'number') setHighlight(action)
    else if (action === 'dismiss') setDismissed(true)
    else if (!event.repeat && matches[index]) choose(matches[index])
    return true
  }
  const popup =
    visible && trigger ? (
      <div
        role="listbox"
        aria-label="Commands"
        className={styles.popup}
        onMouseDown={(event) => event.preventDefault()}
      >
        {!commands && (
          <div className={styles.row} role="status">
            Loading suggestions…
          </div>
        )}
        {matches.map((command, i) => (
          <button
            type="button"
            tabIndex={-1}
            role="option"
            aria-selected={index === i}
            key={command.name}
            ref={(element) => {
              rows.current[i] = element
            }}
            className={styles.row}
            onClick={() => choose(command)}
          >
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              {command.scope === 'Skill' ? (
                <path d="M12 2c1.5 7 3 8.5 10 10-7 1.5-8.5 3-10 10-1.5-7-3-8.5-10-10 7-1.5 8.5-3 10-10Z" />
              ) : (
                <path d="M18 9H6a3 3 0 1 1 3-3v12a3 3 0 1 1-3-3h12a3 3 0 1 1-3 3V6a3 3 0 1 1 3 3Z" />
              )}
            </svg>
            <span className={styles.name}>/{commandName(command.name, trigger.query)}</span>
            {command.argument_hint && <span className={styles.hint}>{command.argument_hint}</span>}
            <span className={styles.description}>
              {command.scope === 'Waku' && command.name === 'incognito'
                ? desktopText(locale, 'commands.incognito_description')
                : command.description}
            </span>
            <span className={styles.scope}>{labels[command.scope]}</span>
          </button>
        ))}
      </div>
    ) : null
  return {
    popup,
    handleKey,
    trackCursor,
    onFocus: () => {
      setFocused(true)
      trackCursor()
    },
    onBlur: () => setFocused(false),
  }
}
