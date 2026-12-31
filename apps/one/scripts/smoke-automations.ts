import { rejects } from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import type { WakuClient } from '@waku/client'
import { automationDraft, validateAutomation } from '../src/automation-editor'
import {
  automationDetail,
  automationInput,
  automationRunRows,
  changeAutomation,
  detailOwner,
  saveAutomation,
  watchAutomations,
  type AutomationHost,
  type AutomationSource,
} from '../src/automations'

async function readHost(source: AutomationSource, readyFor = (_: AutomationHost) => true) {
  const ready = Promise.withResolvers<AutomationHost>()
  const timer = setTimeout(
    () => ready.reject(new Error('Expected automation state did not arrive over SSH.')),
    5000,
  )
  const stop = watchAutomations(
    source,
    (host) => {
      if (host && readyFor(host)) ready.resolve(host)
    },
    () => ready.reject(new Error('Failed to read SSH automations.')),
  )
  try {
    return await ready.promise
  } finally {
    clearTimeout(timer)
    stop()
  }
}

// The caller drops the real OpenSSH master while the manual run waits
// for the same marker as the terminal fixture. Fail before provider dispatch.
export async function stageSshAutomation(client: WakuClient, key: string, identity: object, path: string) {
  if (!/^\/tmp\/goddard-one-ssh-[a-zA-Z0-9]+$/.test(path)) throw new Error('Expected isolated SSH home.')
  const marker = join(path, 'precheck-started')
  const release = join(path, 'release-shell')
  const draft = automationDraft('codex', path)
  const form = validateAutomation(
    {
      ...draft,
      name: 'SSH paused',
      prompt: 'Fixture',
      time: '09:05',
      enabled: false,
      workspace: 'existing',
      sessionId: crypto.randomUUID(),
      precheck: `echo started >> '${marker}'; while [ ! -f '${release}' ]; do sleep 0.05; done; printf paused-check; printf ssh-reason >&2; exit 23`,
      timeout: '45',
    },
    null,
    'en',
  )
  if ('error' in form) throw new Error(form.error)
  const created = await client.request({ type: 'upsertAutomation', input: form.input })
  if (created.type !== 'automation') throw new Error('Could not create SSH automation.')
  const host = await readHost({ key, identity, client })
  const automation = host.state.automations.find((row) => row.id === created.automation.id)
  if (!automation || automation.enabled) throw new Error('Missing paused automation before SSH loss.')
  const detail = automationDetail(host, automation.id)
  const stale = { ...automationInput(automation), name: 'Old editor' }

  const started = await changeAutomation({ host, automation }, 'run', () => host, 'en')
  if (started.type !== 'automationRun') throw new Error('Manual SSH automation did not start.')
  const deadline = Date.now() + 5000
  while (!existsSync(marker)) {
    if (Date.now() >= deadline) throw new Error('The SSH precheck did not enter the waiting state.')
    await Bun.sleep(20)
  }

  return async (next: WakuClient, nextIdentity: object) => {
    const current = await readHost({ key, identity: nextIdentity, client: next }, (doc) =>
      doc.state.runs.some((run) => run.status === 'skippedPrecheck'),
    )
    const [result] = automationRunRows([current], 'SSH paused', 'en')
    const starts = await readFile(marker, 'utf8')
    if (
      current.state.runs.length !== 1 ||
      !result ||
      result.run.id !== started.run.id ||
      result.run.automationId !== detail.id ||
      result.run.trigger !== 'manual' ||
      result.run.sessionId ||
      result.run.precheck?.exitCode !== 23 ||
      starts !== 'started\n'
    )
      throw new Error(
        'Missing or duplicate SSH precheck ' +
          JSON.stringify({
            executions: starts.split('started\n').length - 1,
            runs: current.state.runs.length,
            sameRun: result?.run.id === started.run.id,
            manual: result?.run.trigger === 'manual',
            delivered: !!result?.run.sessionId,
            exit: result?.run.precheck?.exitCode,
          }),
      )
    if (
      result.run.error !== 'paused-check\nssh-reason' ||
      result.run.precheck.detail !== result.run.error ||
      automationRunRows([current], 'paused-check', 'en')[0]?.run.id !== started.run.id ||
      automationRunRows([current], 'ssh-reason', 'en')[0]?.run.id !== started.run.id
    )
      throw new Error('The SSH precheck diagnostics were incomplete or unsearchable after reconnect.')
    const owner = detailOwner([current], detail)
    const restored = owner?.state.automations.find((row) => row.id === detail.id)
    if (!owner || !restored || restored.name !== automation.name || owner.client === host.client)
      throw new Error('The automation detail did not follow the configured SSH host.')
    await rejects(saveAutomation(host, automation, stale, current, 'en'))
    await rejects(changeAutomation({ host, automation }, 'remove', () => current, 'en'))
    const input = { ...automationInput(restored), name: 'Reconnected editor' }
    await saveAutomation(owner, restored, input, current, 'en')
    const updated = await readHost({ key, identity: nextIdentity, client: next })
    const row = updated.state.automations.find((item) => item.id === detail.id)
    if (
      !row ||
      row.name !== input.name ||
      row.enabled ||
      updated.state.runs.length !== 1 ||
      updated.state.runs[0]?.id !== started.run.id
    )
      throw new Error('The fresh SSH edit did not update only the paused definition.')
    await changeAutomation({ host: updated, automation: row }, 'remove', () => updated, 'en')
    const empty = await readHost({ key, identity: nextIdentity, client: next })
    if (empty.state.automations.length || empty.state.runs.length)
      throw new Error('The reconnected SSH automation survived removal.')
    console.log(
      'OpenSSH recovered one skipped manual run, rejected stale edits and accepted a fresh edit and removal.',
    )
  }
}
