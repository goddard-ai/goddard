import { expect, test } from 'bun:test'
import {
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type WakuClient,
} from '@waku/client'
import { prepareAnnotationSubmission } from './annotation-submission'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore } from './follow-up-store'
import { newTask, prepareNewTask } from './new-task'
import { sendPrompt } from './send-prompt'
import { restoreQueuedFollowUp } from './queued-follow-up-edit'

const annotations = prepareAnnotationSubmission(
  [
    {
      id: 1,
      message_id: 'message',
      spans: [{ row: 'row', index: 0, start: 0, end: 5, text: 'quote', block_break: false }],
      comment: 'note',
    },
  ],
  'please fix',
)
const prompt = `${annotations.providerPrefix}please fix`

test('new, direct, and queued messages retain provider and display representations', async () => {
  const task = newTask('project')
  const prepared = prepareNewTask(task, 'please fix', [], annotations)
  expect(prepared.task.messages[0]).toMatchObject({
    content: prompt,
    display_content: annotations.bubble,
  })
  const calls: any[] = []
  const client = {
    request: async (command: any) => {
      calls.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (
        command.type === 'workspace' ||
        command.type === 'promptWithConfiguration' ||
        command.type === 'setDesktopQueuedPrompt'
      )
        return { type: 'ack' }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  await sendPrompt(
    client,
    task,
    'please fix',
    async () => {},
    undefined,
    undefined,
    [],
    false,
    undefined,
    annotations,
  )
  expect(calls.find((call) => call.type === 'promptWithConfiguration')).toMatchObject({
    prompt,
    presentation: { content: prompt, displayContent: annotations.bubble },
  })
  const attachment = {
    path: '/work/file',
    mention: 'file',
    name: 'file',
    is_dir: false,
    is_image: false,
  } as MessageAttachment
  const annotationOnly = { ...annotations, bubble: '> quote\n\nnote\n\n' }
  await sendPrompt(
    client,
    task,
    '',
    async () => {},
    undefined,
    undefined,
    [],
    false,
    undefined,
    annotationOnly,
  )
  expect(calls.filter((call) => call.type === 'promptWithConfiguration').at(-1)).toMatchObject({
    prompt: annotations.providerPrefix.trimEnd(),
    presentation: { displayContent: annotationOnly.bubble },
  })
  await sendPrompt(
    client,
    task,
    'please fix',
    async () => {},
    undefined,
    undefined,
    [attachment],
    false,
    undefined,
    annotations,
  )
  expect(calls.filter((call) => call.type === 'promptWithConfiguration').at(-1)).toMatchObject({
    prompt: `${prompt} ${attachmentPromptToken(attachment)}`,
    presentation: { displayContent: annotations.bubble },
    attachments: [attachment],
  })
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  queue.setClient(client)
  await queue.enqueue({ ...task, status: 'working' }, 'please fix', [], annotations)
  expect(calls.find((call) => call.type === 'setDesktopQueuedPrompt').message).toMatchObject({
    content: prompt,
    display_content: annotations.bubble,
  })
  const resolved = { ...annotations, providerBody: 'expanded command' }
  const expandedPrompt = `${annotations.providerPrefix}expanded command`
  expect(prepareNewTask(task, 'please fix', [], resolved).task.messages[0]).toMatchObject({
    content: expandedPrompt,
    display_content: annotations.bubble,
  })
  await sendPrompt(
    client,
    task,
    'please fix',
    async () => {},
    undefined,
    undefined,
    [],
    false,
    undefined,
    resolved,
  )
  expect(calls.filter((call) => call.type === 'promptWithConfiguration').at(-1)).toMatchObject({
    prompt: expandedPrompt,
    presentation: { displayContent: annotations.bubble },
  })
  await queue.enqueue({ ...task, status: 'working' }, 'please fix', [], resolved)
  expect(
    calls.filter((call) => call.type === 'setDesktopQueuedPrompt').at(-1).message,
  ).toMatchObject({
    content: expandedPrompt,
    display_content: annotations.bubble,
  })
  queue.setClient(null)
})

test('clearing a sent annotation draft preserves newer edits', async () => {
  const client = {
    request: async (command: { type: string }) =>
      command.type === 'getSettings'
        ? { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
        : command.type === 'loadComposerDrafts'
          ? {
              type: 'composerDrafts',
              drafts: {
                sessions: {
                  task: {
                    text: 'please fix',
                    annotations: [{ id: 1, message_id: 'm', spans: [] }],
                  },
                },
              },
            }
          : { type: 'ack' },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task' } as AgentSession
  const version = drafts.drafts.task!.version
  drafts.edit(task, 'newer')
  drafts.clearSubmitted(task, version)
  expect(drafts.drafts.task!.draft.text).toBe('newer')
  expect(drafts.drafts.task!.draft.annotations?.[0]?.id).toBe(1)
  drafts.clearSubmitted(task, drafts.drafts.task!.version)
  expect(drafts.drafts.task!.draft.text).toBe('')
  expect(drafts.drafts.task!.draft.annotations).toHaveLength(0)
})

test('an annotated follow-up restores its original draft before queue removal', async () => {
  const task = { ...newTask('project'), status: 'working' as const }
  const queued: any[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
      if (command.type === 'setDesktopQueuedPrompt') {
        if (command.message) queued.push(command.message)
        else queued.splice(queued.findIndex((message) => message.id === command.queuedMessageId), 1)
        return { type: 'ack' }
      }
      if (command.type === 'hydrateSession')
        return { type: 'session', session: { ...task, queued_messages: [...queued] } }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  queue.setClient(client)
  await queue.enqueue(task, 'please fix', [], annotations)
  const message = queue.queues[task.id]![0]!
  expect(queue.annotationDraft(task.id, { ...message, content: 'changed' })).toBeNull()
  expect(queue.annotationDraft('other', message)).toBeNull()
  await queue.edit(task.id, message.id, (remove) =>
    restoreQueuedFollowUp(drafts, task, message, remove, queue.annotationDraft(task.id, message)),
  )
  expect(queued).toHaveLength(0)
  expect(drafts.drafts[task.id]?.draft.text).toBe('please fix')
  expect(drafts.drafts[task.id]?.draft.annotations).toEqual(annotations.draft.annotations)
  drafts.edit(task, 'please fix this part')
  expect(drafts.drafts[task.id]?.draft.annotations).toEqual(annotations.draft.annotations)
  expect(queue.annotationDraft(task.id, message)).toBeNull()
  await queue.enqueue(task, 'please fix', [], annotations)
  const next = queue.queues[task.id]![0]!
  expect(queue.annotationDraft(task.id, next)).not.toBeNull()
  queue.setClient(null)
  expect(queue.annotationDraft(task.id, next)).toBeNull()
  queue.setClient(client)
  expect(queue.annotationDraft(task.id, next)).not.toBeNull()
  queue.setClient(null)
  queue.setClient({} as WakuClient)
  expect(queue.annotationDraft(task.id, next)).toBeNull()
  queue.setClient(null)
})
