import { desktopText, type DesktopLocale } from './desktop-language'
import type { CustomCommand, WakuClient } from '@waku/client'

export async function loadCustomCommands(client: WakuClient): Promise<CustomCommand[]> {
  const reply = await client.request({ type: 'listCustomCommands' })
  if (reply.type !== 'customCommands') throw new Error('Could not load custom commands.')
  return reply.commands
}

function sameCommand(first: CustomCommand, second: CustomCommand): boolean {
  return (
    first.id === second.id &&
    first.script === second.script &&
    (first.name ?? null) === (second.name ?? null) &&
    (first.shell ?? null) === (second.shell ?? null) &&
    first.icon === second.icon &&
    first.close_on_success === second.close_on_success &&
    (first.created_by_task ?? null) === (second.created_by_task ?? null)
  )
}

export async function changeCustomCommand(
  client: WakuClient,
  draft: CustomCommand | null,
  expected: CustomCommand | null,
  current: () => boolean,
): Promise<CustomCommand[]> {
  const commands = await loadCustomCommands(client)
  if (!current() || !client.connected) throw new Error('The daemon connection changed.')
  if (expected && !commands.some((item) => sameCommand(item, expected)))
    throw new Error('This command changed elsewhere. Refresh and try again.')
  if (draft) {
    if (!draft.script.trim()) throw new Error('A script is required.')
    if (draft.name && commands.some((item) => item.id !== draft.id && item.name === draft.name))
      throw new Error('Another command already uses that name.')
  } else if (!expected) throw new Error('Choose a command to delete.')
  const reply = await client.request(
    draft
      ? { type: 'upsertCustomCommand', command: draft }
      : { type: 'removeCustomCommand', id: expected?.id },
  )
  if (
    reply.type !== 'customCommands' ||
    (draft
      ? !reply.commands.some((item) => sameCommand(item, draft))
      : reply.commands.some((item) => item.id === expected?.id))
  )
    throw new Error('The daemon did not confirm the command change.')
  return reply.commands
}

export function commandLabel(command: CustomCommand) {
  return command.name?.trim() || command.script
}

export function commandSettings(locale: DesktopLocale, query: string, commands: CustomCommand[]) {
  const terms = query.toLowerCase().trim().split(/\s+/)
  const page = [
    desktopText(locale, 'settings.commands'),
    desktopText(locale, 'settings.commands_keywords'),
  ]
    .join(' ')
    .toLowerCase()
  function matches(text: string) {
    const label = text.toLowerCase()
    return terms.every((term) => page.includes(term) || label.includes(term))
  }
  const header = matches(
    desktopText(locale, 'commands.title') + ' ' + desktopText(locale, 'commands.description'),
  )
  const rows = commands.filter((command) => matches(commandLabel(command)))
  return { header, rows, visible: header || rows.length > 0, searching: !!query.trim() }
}
