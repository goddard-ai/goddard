import type { WakuClient } from '@waku/client'
import { daemonSwitch } from '../src/daemon-settings'
import { editComputerSettings } from '../src/computer-settings'
import { hasComputerGrant, rememberComputerGrant } from '../src/computer-approval'
import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { renderCuaApi, type CuaCatalog } from '../../../scripts/cua-api'

// Exercise only catalog discovery and pure JavaScript. No capture, app launch,
// accessibility prompt, provider or desktop input is needed.
export async function checkComputerUse(bundle: string, home: string) {
  const resources = join(bundle, 'Contents/Resources')
  const helper = 'One Computer Use.app'
  const fingerprint = 'Contents/Resources/.goddard-helper-fingerprint'
  const packaged = join(bundle, 'Contents/Helpers', helper)
  const version = (await readFile(join(packaged, fingerprint), 'utf8')).trim()
  if (!/^[0-9a-f]{64}$/.test(version)) throw new Error('Invalid Computer Use helper fingerprint.')
  const profile = await readFile(join(resources, 'goddard-daemon-profile'), 'utf8')
  const support = join(home, 'Library/Application Support')
  const runtime = join(support, profile === 'debug' ? 'Goddard Debug' : 'Goddard', 'Runtime')
  const installed = join(support, 'Goddard/Computer Use', version, helper)
  const skill = 'skills/goddard-computer-use/SKILL.md'
  // The daemon stages these copies on a background thread at startup.
  const deadline = Date.now() + 15000
  while (!existsSync(join(runtime, skill)) || !existsSync(join(installed, fingerprint))) {
    if (Date.now() >= deadline) throw new Error('The bundled daemon did not stage Computer Use.')
    await Bun.sleep(50)
  }
  if ((await readFile(join(installed, fingerprint), 'utf8')).trim() !== version)
    throw new Error('The staged Computer Use helper does not match the bundle.')
  const env = { HOME: home, PATH: '/usr/bin:/bin' }
  const catalog = Bun.spawnSync(
    [join(installed, 'Contents/MacOS/One Computer Use'), 'list-tools'],
    {
      env,
      timeout: 15000,
    },
  )
  if (catalog.exitCode !== 0)
    throw new Error('The staged Computer Use helper could not list tools.')
  const catalogData = JSON.parse(catalog.stdout.toString()) as CuaCatalog
  const staged = await readFile(join(runtime, skill), 'utf8')
  // Swift dictionaries do not guarantee JSON property order across launches.
  // Compare the exposed methods, and check the staged document byte for byte.
  const methods = (source: string) =>
    [...source.matchAll(/^  (.+?)\(args\??:/gm)].map((match) => match[1]).sort()
  const expected = methods(renderCuaApi(catalogData))
  if (
    !expected.length ||
    staged !== (await readFile(join(resources, skill), 'utf8')) ||
    JSON.stringify(methods(staged)) !== JSON.stringify(expected)
  )
    throw new Error('The staged Computer Use skill does not match the native tools.')
  const requests = ['var counter = 40; jsRepl.write(counter)', 'jsRepl.write(counter + 2)'].map(
    (code, id) =>
      JSON.stringify({
        jsonrpc: '2.0',
        id,
        method: 'tools/call',
        params: { name: 'js', arguments: { code } },
      }),
  )
  const repl = Bun.spawnSync([join(runtime, 'goddard_js_repl')], {
    env,
    cwd: home,
    stdin: Buffer.from(requests.join('\n') + '\n'),
    timeout: 15000,
  })
  if (repl.exitCode !== 0) throw new Error('The staged Computer Use REPL failed to start.')
  const replies = repl.stdout
    .toString()
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line))
  if (
    replies.length !== 2 ||
    replies.some(
      (reply, id) =>
        reply.id !== id ||
        reply.result?.isError ||
        reply.result?.content?.[0]?.text !== String(40 + id * 2),
    )
  )
    throw new Error('The staged JavaScript REPL failed to retain state between requests.')
  console.log(
    'Bundled daemon staged the signed Computer Use helper, matching skill and persistent JavaScript REPL.',
  )
}

// Exercise settings persistence against a disposable daemon without launching a
// provider, requesting OS permissions or granting access to an installed app.
export async function checkComputerSettings(client: WakuClient, observer: WakuClient) {
  const grant = {
    bundleId: 'invalid.fixture.' + crypto.randomUUID(),
    appName: 'Fixture',
    verified: true,
  }
  const current = () => client.connected
  const experiment = 'computer_use_experiment_enabled'
  const original = await daemonSwitch(experiment, client)
  await daemonSwitch(experiment, client, true)
  await editComputerSettings(client, { enabled: true }, current)
  await rememberComputerGrant(client, grant, current)
  if (!(await hasComputerGrant(observer, grant)))
    throw new Error('The saved Computer Use grant did not reach the second client.')
  await daemonSwitch(experiment, client, false)
  const disabled = await observer.request({ type: 'getSettings' })
  if (
    disabled.type !== 'settings' ||
    disabled.settings.computer_use_enabled ||
    disabled.settings.computer_use_experiment_enabled ||
    (await hasComputerGrant(observer, grant))
  )
    throw new Error('Experiment opt-out left Computer Use enabled.')
  await daemonSwitch(experiment, client, true)
  const revealed = await observer.request({ type: 'getSettings' })
  if (revealed.type !== 'settings' || revealed.settings.computer_use_enabled)
    throw new Error('Revealing Computer Use re-enabled access.')
  await editComputerSettings(client, { revoke: grant }, current)
  const revoked = await observer.request({ type: 'getSettings' })
  if (
    revoked.type !== 'settings' ||
    revoked.settings.computer_use_allowed_apps.some((saved) => saved.bundleId === grant.bundleId)
  )
    throw new Error('Revocation did not remove the saved app grant.')
  await daemonSwitch(experiment, client, original)
  console.log(
    'Two daemon clients confirmed Computer Use opt-in, grant persistence, opt-out and revocation.',
  )
}
