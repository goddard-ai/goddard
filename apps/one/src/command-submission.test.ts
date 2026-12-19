import { expect, test } from 'bun:test'
import type { AgentSession, SlashCommand, WakuClient } from '@waku/client'
import { prepareAnnotationSubmission } from './annotation-submission'
import { resolveAnnotatedCommand, resolveCommandSubmission } from './command-submission'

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
