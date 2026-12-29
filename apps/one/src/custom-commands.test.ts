import { expect, test } from 'bun:test'
import type { CustomCommand, WakuClient } from '@waku/client'
import { commandIcons } from '../scripts/command-icons'

import { changeCustomCommand, commandSettings } from './custom-commands'
import { desktopText } from './desktop-language'
import { settingsPageOrder } from './settings-search'

const command: CustomCommand = {
  id: 'a',
  name: ' Preview build ',
  script: 'echo staging',
  icon: 'git_hub',
  close_on_success: false,
  created_by_task: 'task',
}

test('commands use desktop assets and sit between Providers and Terminal', async () => {
  expect(await commandIcons()).toEqual(
    await Bun.file(new URL('./command-icons.tsx', import.meta.url)).text(),
  )

  const index = settingsPageOrder.indexOf('commands')
  expect(settingsPageOrder.slice(index - 1, index + 2)).toEqual(['providers', 'commands', 'terminal'])
})

test('search uses localized page terms and command display names, with script fallback only for unnamed commands', () => {
  const unnamed = { ...command, id: 'b', name: '  ' }
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const title = desktopText(locale, 'settings.commands')
    expect(commandSettings(locale, title, [command, unnamed])).toMatchObject({
      header: true,
      rows: [command, unnamed],
    })
    expect(commandSettings(locale, title + ' BUILD preview', [command, unnamed]).rows).toEqual([command])
    expect(commandSettings(locale, 'staging', [command, unnamed]).rows).toEqual([unnamed])
    expect(commandSettings(locale, 'unmatched-query', [command]).visible).toBe(false)
    expect(commandSettings(locale, ' ', [])).toMatchObject({ visible: true, searching: false })
  }
})

test('editing preserves attribution, rejects changed originals and never removes after switching hosts', async () => {
  const calls: unknown[] = []
  const draft = { ...command, script: 'echo edited' }
  let stored = command
  const client = {
    connected: true,
    async request(request: { type: string }) {
      calls.push(request)
      if (request.type === 'upsertCustomCommand') stored = draft
      return { type: 'customCommands', commands: request.type === 'removeCustomCommand' ? [] : [stored] }
    },
  } as unknown as WakuClient
  expect(await changeCustomCommand(client, draft, command, () => true)).toEqual([draft])
  expect(calls[1]).toEqual({ type: 'upsertCustomCommand', command: draft })
  await expect(changeCustomCommand(client, null, command, () => true)).rejects.toThrow(
    'changed elsewhere',
  )
  await expect(changeCustomCommand(client, null, draft, () => false)).rejects.toThrow(
    'connection changed',
  )
  expect(calls.slice(2)).toEqual([{ type: 'listCustomCommands' }, { type: 'listCustomCommands' }])
  expect(await changeCustomCommand(client, null, draft, () => true)).toEqual([])
  expect(calls.at(-1)).toEqual({ type: 'removeCustomCommand', id: 'a' })
})
