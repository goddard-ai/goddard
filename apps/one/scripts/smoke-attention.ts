import { deepEqual, equal, ok, rejects } from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { WakuClient } from '@waku/client'
import { requestText } from '../src/desktop-language'
import { bindAttention, createLiveRuntimeStore } from '../src/live-runtime-store'
import { activateNewTask, newTask, prepareNewTask } from '../src/new-task'
import { addProject } from '../src/projects'
import { sendPrompt } from '../src/send-prompt'
import { configurePeer } from './smoke-first-prompt'

export async function checkAttention(
  client: WakuClient,
  directory: string,
  checkout: string,
  reconnect: () => Promise<WakuClient>,
  openSibling: () => Promise<{ client: WakuClient; close(): Promise<void> }>,
) {
  const fixture = new URL('./fixtures/attention-peer.py', import.meta.url)
  const { binary, settings } = await configurePeer(client, directory, fixture)
  const project = await addProject(client, checkout)
  const prepared = prepareNewTask(newTask(project.id), 'Ask for a decision')
  const { task } = prepared
  await activateNewTask(client, prepared)
  const live = createLiveRuntimeStore(() => {})
  async function waitFor(name: string, ready: () => boolean) {
    const deadline = Date.now() + 8000
    while (!ready()) {
      if (Date.now() > deadline) throw new Error('Timed out waiting for ' + name + ': ' + live.error)
      await Bun.sleep(25)
    }
  }
  async function reopen() {
    live.clear()
    client = await reconnect()
    const reply = await client.request({ type: 'hydrateSession', sessionId: task.id })
    ok(reply.type === 'session' && reply.session)
    await live.open(client, reply.session)
  }
  try {
    const checked = {
      async request(...args: Parameters<WakuClient['request']>) {
        const [command] = args
        if (command.type === 'start') equal(command.options.binary, binary)
        return client.request(...args)
      },
    } as WakuClient
    await sendPrompt(checked, task, prepared.text, () => live.open(client, task), undefined, prepared)
    await waitFor('approval', () => !!live.permission)
    const permission = live.permission!
    const decline = permission.options.find((option) => option.id === 'decline')
    ok(decline && !decline.allow)
    equal(requestText('ja', decline.labelI18n, decline.label), '拒否')
    equal(requestText('zh-CN', decline.labelI18n, decline.label), '拒绝')
    equal(requestText('ja', permission.detailI18n, permission.detail), permission.detail)
    const old = bindAttention(live, () => true)
    await reopen()
    await waitFor('restored approval', () => !!live.permission)
    equal(live.permission?.requestId, permission.requestId)
    const restored = live.permission?.options.find((option) => option.id === 'decline')
    ok(restored && !restored.allow)
    equal(requestText('ja', restored.labelI18n, restored.label), '拒否')
    await rejects(old.respondPermission(permission.requestId, 'accept'), /no longer active/)
    await bindAttention(live, () => true).respondPermission(permission.requestId, 'decline')
    await waitFor('initial question', () => !!live.userInput)
    const initial = live.userInput!
    equal(initial.questions[0]?.question, 'Which project?')
    const stale = bindAttention(live, () => true)
    const sibling = await openSibling()
    const other = createLiveRuntimeStore(() => {})
    try {
      const reply = await sibling.client.request({ type: 'hydrateSession', sessionId: task.id })
      ok(reply.type === 'session' && reply.session)
      await other.open(sibling.client, reply.session)
      await waitFor('same question in second client', () => other.userInput?.requestId === initial.requestId)
      await bindAttention(other, () => true).respondUserInput(initial.requestId, [
        { questionId: 'note', answers: ['Desktop'] },
      ])
      await waitFor('replacement in both clients', () =>
        live.userInput?.questions.length === 2 && other.userInput?.questions.length === 2)
      equal(live.userInput?.requestId, other.userInput?.requestId)
      await rejects(stale.respondUserInput(initial.requestId, [
        { questionId: 'note', answers: ['Old draft'] },
      ]), /no longer active/)
    } finally {
      other.clear()
      await sibling.close()
    }
    const input = live.userInput!
    deepEqual(input.questions.map((q) => q.id), ['target', 'note'])
    const previous = bindAttention(live, () => true)
    await reopen()
    await waitFor('restored questions', () => !!live.userInput)
    equal(live.userInput?.requestId, input.requestId)
    await rejects(previous.respondUserInput(input.requestId, []), /no longer active/)
    await bindAttention(live, () => true).respondUserInput(input.requestId, [
      { questionId: 'target', answers: ['Worktree'] },
      { questionId: 'note', answers: ['Review the staged changes'] },
    ])
    await waitFor('turn completion', () => live.live?.session.turns.at(-1)?.status === 'completed')
    deepEqual(
      live.live?.session.messages.filter((message) => message.role === 'assistant').map((message) => message.content),
      ['Answers received'],
    )
    equal(live.permission, null)
    equal(live.userInput, null)
    const replies = (await readFile(join(checkout, 'decisions.jsonl'), 'utf8')).trim().split('\n')
    deepEqual(replies.map((line) => JSON.parse(line)), [
      { id: 'approval', result: { decision: 'decline' } },
      { id: 'scope', result: { answers: { note: { answers: ['Desktop'] } } } },
      { id: 'input', result: { answers: {
        target: { answers: ['Worktree'] }, note: { answers: ['Review the staged changes'] },
      } } },
    ])
  } finally {
    live.clear()
    if (client.connected) await client.request({ type: 'updateSettings', settings })
  }
}
