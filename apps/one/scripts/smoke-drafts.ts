import { loadComposerDrafts, type AgentSession, type WakuClient } from '@waku/client'
import { createComposerDraftStore } from '../src/composer-draft-store'
import { composerDraftTarget, saveTaskDraft } from '../src/composer-drafts'
import { desktopDeepLink } from '../src/desktop-deep-link'
import { createDesktopWorkspaceCatalogs } from '../src/desktop-workspace-catalogs'
import { bindRemoteDrafts } from '../src/remote-service-bindings'
import { remoteDraftStore } from '../src/remote-composer'
import { createRemoteDaemons, type RemoteLinkFactory } from '../src/remote-daemons'

export async function setFixtureDrafts(client: WakuClient, enabled: boolean) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not read fixture daemon settings.')
  if (settings.settings.composer_drafts_experiment_enabled !== enabled) {
    const updated = await client.request({
      type: 'updateSettings',
      settings: { ...settings.settings, composer_drafts_experiment_enabled: enabled },
    })
    if (updated.type !== 'ack') throw new Error('Could not change draft persistence in the fixture daemon.')
  }
}

export async function checkDisabledDraft(client: WakuClient, settingsClient: WakuClient, task: AgentSession) {
  await setFixtureDrafts(settingsClient, false)
  const store = createComposerDraftStore(client)
  async function waitFor(status: 'ready' | 'disabled') {
    const deadline = Date.now() + 5000
    while (store.status !== status && Date.now() < deadline) await Bun.sleep(20)
    if (store.status !== status) throw new Error('The composer missed a draft settings change.')
  }
  try {
    await store.load()
    await waitFor('disabled')
    store.edit(task, 'Temporary text')
    store.edit(task, '')
    await store.save(task)
    await setFixtureDrafts(settingsClient, true)
    await waitFor('ready')
    const restored = store.drafts[task.id]?.draft
    if (restored?.text !== 'Smoke test draft' || restored.attachments?.length !== 1)
      throw new Error('Clearing a temporary edit replaced an unseen saved draft.')
    await setFixtureDrafts(settingsClient, false)
    await waitFor('disabled')
    await setFixtureDrafts(settingsClient, true)
    await waitFor('ready')
  } finally {
    store.setClient(null)
  }
}

export async function stageLinkedDraft(
  host: Parameters<RemoteLinkFactory>[0],
  link: Awaited<ReturnType<RemoteLinkFactory>>,
  task: AgentSession,
) {
  const projectId = task.project_id
  const target = composerDraftTarget({ id: 'draft' }, projectId)
  await setFixtureDrafts(link.client, true)
  await saveTaskDraft(link.client, target, { text: 'Existing draft' })
  // The enclosing SSH fixture owns the connection through its reconnect check.
  const remotes = createRemoteDaemons(async () => ({ ...link, close() {} }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const unbind = bindRemoteDrafts(remotes)
  try {
    remotes.setHosts([host])
    await remotes.connect(host.id)
    const identity = remotes.identityFor(host.id)
    if (!identity || !await catalogs.selection.select({
      hostId: host.id, identity, projectId, sessionId: task.id,
    })) throw new Error('Could not select the remote task for draft routing.')
    const store = remoteDraftStore(identity)
    const deadline = Date.now() + 5000
    while (store.status === 'loading' && Date.now() < deadline) await Bun.sleep(20)
    if (store.status !== 'ready') throw new Error('The SSH composer did not load saved drafts.')
    const selected = catalogs.selectedRemoteProject()
    if (selected?.identity !== identity || selected.projectId !== projectId ||
        !catalogs.startRemoteDraft(host.id, identity, projectId, { incognito: true }))
      throw new Error('Could not start the private SSH draft.')
    const id = catalogs.selection.state.draftIncognitoId
    if (!id) throw new Error('The private SSH draft has no identity.')
    const privateTarget = composerDraftTarget({ id, incognito: true }, projectId)
    store.edit(privateTarget, 'Private text')
    await store.save(privateTarget)
    for (const prompt of ['Review+changes', 'Check+tests']) {
      const command = desktopDeepLink('goddard-preview://new-task?prompt=' + prompt)
      const owner = catalogs.selectedRemoteProject()
      if (command?.kind !== 'new-task' || !command.prompt || !owner ||
          !catalogs.startRemoteDraft(owner.hostId, owner.identity, owner.projectId, {
            linkedPrompt: command.prompt,
          })) throw new Error('Could not append the SSH project prompt.')
    }
    await store.save(target)
    if (store.drafts[privateTarget.id]?.draft.text !== 'Private text')
      throw new Error('The SSH prompt changed a private draft.')
  } finally {
    unbind()
    catalogs.dispose()
    await remotes.stop()
  }

  return async (reconnected: WakuClient) => {
    const drafts = await loadComposerDrafts(reconnected)
    if (drafts.new_sessions?.[projectId]?.text !== 'Existing draft\n\nReview changes\n\nCheck tests' ||
        JSON.stringify(drafts).includes('Private text'))
      throw new Error('SSH project prompts or private draft isolation failed across reconnect.')
  }
}
