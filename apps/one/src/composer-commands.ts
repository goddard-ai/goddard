import type { AgentSession, SlashCommand } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'

const rank = { Builtin: 0, Waku: 0, Project: 1, User: 2, Skill: 3 }
export function mergeCommands(
  commands: readonly SlashCommand[],
  reported: AgentSession['available_commands'],
) {
  const merged = new Map(commands.map((command) => [command.name, command]))
  for (const item of reported ?? []) {
    const known = merged.get(item.name)
    if (!known)
      merged.set(item.name, {
        name: item.name,
        description: item.description ?? '',
        scope: 'Builtin',
        argument_hint: null,
        template: null,
      })
    else if (!known.description && item.description)
      merged.set(item.name, { ...known, description: item.description })
  }
  return [...merged.values()].sort(
    (a, b) => rank[a.scope] - rank[b.scope] || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0),
  )
}

export function managedCommands(
  commands: readonly SlashCommand[],
  clear: string,
  counsel?: string,
) {
  const local = (name: string, description: string): SlashCommand => ({
    name,
    description,
    scope: 'Waku',
    argument_hint: null,
    template: null,
  })
  const additions = [local('clear', clear)]
  if (counsel) additions.push(local('counsel', counsel))
  return mergeCommands([...commands, ...additions], [])
}

export function commandTrigger(text: string, cursor: number) {
  const end = Math.min(cursor, text.length)
  const start = text.lastIndexOf('\n', end - 1) + 1
  if (text[start] !== '/' || end <= start) return null
  const query = text.slice(start + 1, end)
  return /\s/u.test(query) ? null : { query, start, end }
}
// Mirrors SIDE_CHAT_HIDDEN_COMMANDS in the desktop autocomplete.
export function sideChatCommandHidden(name: string) {
  return name === 'side' || name === 'incognito' || name === 'land' || name === 'resume'
}

export function commandMatches(
  commands: readonly SlashCommand[],
  query: string,
  incognito: boolean,
  sideChat = false,
) {
  return commands
    .flatMap((command) => {
      if (sideChat && sideChatCommandHidden(command.name)) return []
      if (!incognito && command.name === 'incognito') return []
      const score = fuzzyScore(query, command.name)
      return score === null ? [] : [{ command, score }]
    })
    .sort((a, b) => b.score - a.score)
    .slice(0, 64)
    .map((row) => row.command)
}
export function insertCommand(
  text: string,
  trigger: NonNullable<ReturnType<typeof commandTrigger>>,
  name: string,
) {
  const prefix = text.slice(0, trigger.start) + '/' + name + ' '
  return { text: prefix + text.slice(trigger.end), cursor: prefix.length }
}
export function commandKey(key: string, selected: number, count: number) {
  if (key === 'Escape') return 'dismiss'
  if (!count) return null
  if (key === 'ArrowUp' || key === 'ArrowDown')
    return (selected + (key === 'ArrowUp' ? -1 : 1) + count) % count
  if (key === 'Tab' || key === 'Enter') return 'accept'
  return null
}
