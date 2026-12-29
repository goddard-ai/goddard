import { recordPrompt } from './next-action'
import { submittedPrompt } from './suggested-prompts'
import type { DesktopLocale } from './desktop-language'
import { atomPayloadContent, type AgentSession, type WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import { inspectMessageRewind, type RewindTarget } from './rewind-preflight'
import { createRewindWorkflow, rewindMessageVersion } from './rewind-workflow'
import { fenceRemoteRewind, unfenceRemoteRewind } from './remote-rewind-fence'
import { sendPrompt } from './send-prompt'

const workflows = new WeakMap<Storage, Map<string, ReturnType<typeof createRewindWorkflow>>>()

function workflow(storage: Storage, scope: string) {
  let scopes = workflows.get(storage)
  if (!scopes) workflows.set(storage, (scopes = new Map()))
  let existing = scopes.get(scope)
  if (!existing) scopes.set(scope, (existing = createRewindWorkflow(storage, scope)))
  return existing
}

/** Owns rewind recovery for a single remote transport and task visit. */
export function createRemoteRewind(
  storage: Storage,
  scope: string,
  client: WakuClient,
  current: () => boolean,
  drafts: ReturnType<typeof createComposerDraftStore>,
  queue: RemoteQueue,
  observe: (task: AgentSession) => Promise<void>,
  gitDaemon: string,
) {
  return createTaskRewind(workflow(storage, scope), client, current, drafts, queue, observe, {
    daemon: gitDaemon,
    remoteScope: scope,
  })
}

export function createTaskRewind(
  flow: ReturnType<typeof createRewindWorkflow>,
  client: WakuClient,
  current: () => boolean,
  drafts: ReturnType<typeof createComposerDraftStore>,
  queue: RemoteQueue,
  observe: (task: AgentSession) => Promise<void>,
  git: { daemon: string; remoteScope?: string },
) {
  const fence = (id: string) => fenceRemoteRewind(queue, id)
  const unfence = (id: string) => unfenceRemoteRewind(queue, id)
  const active = () => client.connected && client.checkedRewindAvailable && current()
  const assertCurrent = () => {
    if (!active()) throw new Error('The selected task changed.')
  }
  return {
    client,
    flow,
    fence,
    unfence,
    async prepare(target: RewindTarget) {
      assertCurrent()
      if (flow.pending(target.taskId)) throw new Error('Inspect the saved rewind edit first.')
      const prepared = await inspectMessageRewind(client, target)
      assertCurrent()
      return {
        target,
        originalMessageVersion: rewindMessageVersion(prepared.message),
        text: atomPayloadContent(
          prepared.message.display_content ?? prepared.message.content,
          prepared.message.atoms,
        ),
      }
    },
    async execute(
      edit: { target: RewindTarget; originalMessageVersion: string; text: string },
      locale: DesktopLocale = 'en',
    ) {
      assertCurrent()
      const id = edit.target.taskId
      if (!drafts.beginSend(id, 'rewind')) throw new Error('A message is already being sent.')
      if (!fence(id)) {
        drafts.endSend(id)
        throw new Error('Wait for the current follow-up to finish before rewinding.')
      }
      try {
        return await flow.execute(
          client,
          edit.target,
          edit.text,
          edit.originalMessageVersion,
          async (session, prompt, attachments, replacement, assertReady) => {
            await sendPrompt(
              client,
              session,
              prompt,
              async () => {
                assertCurrent()
                await observe(session)
                assertCurrent()
              },
              undefined,
              undefined,
              attachments,
              true,
              replacement,
              undefined,
              assertReady,
            )
            if (!session.incognito)
              recordPrompt(client, session.id, submittedPrompt(locale, prompt))
          },
          active,
          git,
        )
      } finally {
        drafts.endSend(id)
        try {
          if (!flow.pending(id)) unfence(id)
        } catch {
          // An unreadable recovery record keeps follow-ups fenced.
        }
      }
    },
  }
}
