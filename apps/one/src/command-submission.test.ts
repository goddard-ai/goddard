import { expect, test } from 'bun:test'
import type { AgentSession, SlashCommand, WakuClient } from '@waku/client'
import { prepareAnnotationSubmission } from './annotation-submission'
import { newTask, prepareNewTask } from './new-task'
import {
  commandPresentation,
  isIncognitoSubmission,
  resolveAnnotatedCommand,
  resolveCommandSubmission,
} from './command-submission'

test('the reserved incognito command cannot be forwarded as an ordinary or annotated prompt', () => {
  for (const text of ['/incognito', '  /incognito private text  ', '/incognito\nmessage']) {
    expect(isIncognitoSubmission(text)).toBe(true)
    expect(() => commandPresentation(text)).toThrow('Use /incognito in a new task')
    expect(() => commandPresentation(text, prepareAnnotationSubmission([], text))).toThrow(
      'Use /incognito in a new task',
    )
  }
  for (const text of ['/incognito-extra', '/Incognito', 'please use /incognito'])
    expect(isIncognitoSubmission(text)).toBe(false)
})

const command = (
  name: string,
  scope: SlashCommand['scope'],
  template: string | null = null,
): SlashCommand => ({
  name,
  scope,
  template,
  description: '',
  argument_hint: null,
})

test('expands catalog templates and provider skill syntax without changing unknown commands', () => {
  const catalog = [
    command('review', 'Project', 'Review $1 and $2: $ARGUMENTS'),
    command('deploy', 'Skill'),
  ]
  expect(resolveCommandSubmission('codex', '/review one two', catalog)).toBe(
    'Review one and two: one two',
  )
  expect(resolveCommandSubmission('codex', '/deploy now', catalog)).toBe('$deploy now')
  expect(resolveCommandSubmission('pi', '/deploy now', catalog)).toBe('/skill:deploy now')
  expect(resolveCommandSubmission('claude', 'Use [skill "deploy" (name: deploy)]', catalog)).toBe(
    'Use (use the "deploy" skill)',
  )
  expect(resolveCommandSubmission('codex', '/unknown now', catalog)).toBe('/unknown now')
  expect(
    resolveCommandSubmission('codex', '/review one', [command('review', 'Project', 'Review')]),
  ).toBe('Review\n\none')
})

test('discovers commands before resolving an annotated prompt and keeps its bubble unchanged', async () => {
  const calls: any[] = []
  const client = {
    request: async (request: any) => {
      calls.push(request)
      if (request.type === 'getSettings')
        return {
          type: 'settings',
          settings: { provider_binary_overrides: { codex: '/bin/custom' } },
        }
      if (request.type === 'workspace')
        return {
          type: 'workspace',
          result: {
            type: 'slashCommands',
            commands: [command('review', 'Project', 'Inspect $ARGUMENTS')],
          },
        }
      throw new Error('unexpected request')
    },
  } as unknown as WakuClient
  const task = { provider: 'codex' } as AgentSession
  const annotation = prepareAnnotationSubmission(
    [
      {
        id: 1,
        message_id: 'm',
        spans: [{ row: 'r', index: 0, start: 0, end: 5, text: 'quote', block_break: false }],
      },
    ],
    '/review changes',
  )
  const result = await resolveAnnotatedCommand(
    client,
    task,
    '/project',
    '/review changes',
    [],
    annotation,
  )
  expect(result.providerBody).toBe('Inspect changes')
  expect(result.bubble).toBe(annotation.bubble)
  expect(calls[1].operation).toEqual({
    type: 'discoverSlashCommands',
    provider: 'codex',
    project_root: '/project',
    binary_override: '/bin/custom',
  })
  await expect(
    resolveAnnotatedCommand(
      {
        request: async () => {
          throw new Error('offline')
        },
      } as unknown as WakuClient,
      task,
      '/project',
      '/review changes',
      [],
      annotation,
    ),
  ).rejects.toThrow('offline')
})

test('new tasks keep the invocation and store the expanded first turn separately', async () => {
  expect(commandPresentation('normal /text')).toBeUndefined()
  expect(commandPresentation('use [skill "deploy" (name: deploy)]')).toBeDefined()
  const task = newTask('project')
  const text = '/review changes'
  const client = {
    request: async (req: any) =>
      req.type === 'getSettings'
        ? { type: 'settings', settings: {} }
        : {
            type: 'workspace',
            result: {
              type: 'slashCommands',
              commands: [
                command('review', 'Project', 'Inspect $1'),
                command('empty', 'User', '$1'),
              ],
            },
          },
  } as unknown as WakuClient
  const resolve = (typed: string) =>
    resolveAnnotatedCommand(client, task, '/repo', typed, [], commandPresentation(typed)!)
  const prepared = prepareNewTask(task, text, [], await resolve(text))
  expect(prepared.task.messages[0]).toMatchObject({
    content: 'Inspect changes',
    display_content: text,
  })
  expect(prepared.text).toBe(text)
  await expect(resolve('/empty')).rejects.toThrow('empty message')
})

test('suggested text stays literal while the incognito guard remains active', () => {
  for (const text of ['/land', '/compact', '/deploy', 'use [skill "deploy" (name: deploy)]']) {
    expect(commandPresentation(text, undefined, 'suggestion')).toBeUndefined()
    expect(commandPresentation(text)).toBeDefined()
  }
  expect(() => commandPresentation('/incognito', undefined, 'suggestion')).toThrow()
})
