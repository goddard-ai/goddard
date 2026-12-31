import { withManagedGoalCommand } from '@waku/client/composer-autocomplete'
import { mergeCommands } from './composer-commands'
import {
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type ProviderKind,
  type SlashCommand,
  type WakuClient,
} from '@waku/client'
import { prepareAnnotationSubmission, type AnnotationSubmission } from './annotation-submission'

/** Resolve the same catalog-backed templates and skill references as the desktop composer. */
export function resolveCommandSubmission(
  provider: ProviderKind,
  prompt: string,
  commands: readonly SlashCommand[],
): string {
  let resolved = prompt
  for (const command of commands) {
    if (command.scope !== 'Skill') continue
    const token = `[skill "${command.name}" (name: ${command.name})]`
    const value =
      provider === 'codex' || provider === 'fx'
        ? `$${command.name}`
        : `(use the "${command.name}" skill)`
    resolved = resolved.split(token).join(value)
  }
  if (!resolved.startsWith('/')) return resolved
  const invocation = resolved.slice(1)
  const boundary = invocation.search(/\s/u)
  const name = boundary < 0 ? invocation : invocation.slice(0, boundary)
  const args = boundary < 0 ? '' : invocation.slice(boundary).trim()
  if (commands.some((command) => command.name === name && command.scope === 'Skill')) {
    if (provider === 'codex' || provider === 'fx') return `$${invocation}`
    if (provider === 'pi' || provider === 'ohMyPi') return `/skill:${invocation}`
  }
  const template = commands.find((command) => command.name === name)?.template
  if (template == null) return resolved
  return expandCommandTemplate(template, args)
}

export function expandCommandTemplate(template: string, args: string) {
  const positional = args ? args.split(/\s+/u) : []
  let consumed = false
  const expanded = template.replace(/\$(ARGUMENTS|@|[1-9])/gu, (_, key: string) => {
    consumed = true
    return key === 'ARGUMENTS' || key === '@' ? args : (positional[Number(key) - 1] ?? '')
  })
  return !consumed && args ? `${expanded}\n\n${args}` : expanded
}

/** Reserved by the desktop; do not send it as ordinary provider text. */
export function isIncognitoSubmission(text: string) {
  return /^\/incognito(?:\s|$)/u.test(text.trim())
}

export function commandPresentation(
  text: string,
  annotations?: AnnotationSubmission,
  source?: 'suggestion',
) {
  if (isIncognitoSubmission(text))
    throw new Error('Use /incognito in a new task before sending. Your draft was kept.')
  if (source === 'suggestion') return undefined
  if (annotations) return annotations
  const typed = text.trim()
  return typed.startsWith('/') || typed.includes('[skill ')
    ? prepareAnnotationSubmission([], typed)
    : undefined
}

/** Discover only when syntax can need resolution; preserve the draft if discovery fails. */
export async function resolveAnnotatedCommand(
  client: WakuClient,
  task: AgentSession,
  projectRoot: string,
  text: string,
  attachments: readonly MessageAttachment[],
  annotations: AnnotationSubmission,
  mode: 'all' | 'skills' = 'all',
): Promise<AnnotationSubmission> {
  if (annotations.requestAgentRename) return annotations
  const body = [text.trim(), attachments.map(attachmentPromptToken).join(' ')]
    .filter(Boolean)
    .join(' ')
  if (!body.startsWith('/') && !body.includes('[skill ')) return annotations
  const commands = await discoverTaskCommands(client, task, projectRoot)
  const providerBody = resolveCommandSubmission(
    task.provider,
    body,
    mode === 'skills' ? commands.filter((command) => command.scope === 'Skill') : commands,
  )
  if (!providerBody.trim() && !annotations.providerPrefix)
    throw new Error('The command expanded to an empty message. The draft was kept.')
  return { ...annotations, providerBody }
}

export async function discoverTaskCommands(
  client: WakuClient,
  task: AgentSession,
  projectRoot: string,
) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  const result = await client.request({
    type: 'workspace',
    operation: {
      type: 'discoverSlashCommands',
      provider: task.provider,
      project_root: projectRoot,
      binary_override: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
    },
  })
  if (result.type !== 'workspace' || result.result.type !== 'slashCommands')
    throw new Error('Could not load commands for this task. The draft was kept.')
  return withManagedGoalCommand(
    task.provider,
    mergeCommands(result.result.commands, task.available_commands),
    'Goal',
  )
}
