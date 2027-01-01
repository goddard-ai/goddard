import assert from 'node:assert/strict'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { $ } from 'bun'
import config from '../one.config'
import { dependencies } from '../package.json'

const root = resolve(import.meta.dir, '..')
const cache = join(root, '.one')
mkdirSync(cache, { recursive: true })
const project = mkdtempSync(join(cache, 'link-probe-'))
const dir = mkdtempSync('/tmp/goddard-links-')
const id = crypto.randomUUID()
const scheme = `one-probe-${id}`
const cold = `${scheme}://task/6e72122c-db05-47c2-b582-0044fde480e7`
const warm = `${scheme}://new-task?prompt=hello`
const app = join(dir, 'GoddardLinkProbe.app')
const plist = join(app, 'Contents/Info.plist')
const log = join(dir, 'out')

try {
  // Use the preview router and real listener without starting a daemon or opening user data.
  cpSync(join(import.meta.dir, 'link-probe/app'), join(project, 'app'), { recursive: true })
  cpSync(join(root, 'tsconfig.json'), join(project, 'tsconfig.json'))
  writeFileSync(
    join(project, 'package.json'),
    JSON.stringify({
      name: 'goddard-link-probe',
      private: true,
      dependencies: { one: dependencies.one, onyxia: dependencies.onyxia },
    }),
  )
  writeFileSync(
    join(project, 'one.config.ts'),
    'export default ' +
      JSON.stringify({
        app: { name: 'GoddardLinkProbe' },
        native: { app: {} },
        router: config.router,
      }),
  )
  await $`bun ${join(import.meta.dir, 'one.ts')} build --target macos --signing-identity -`.cwd(
    project,
  )
  await $`ditto ${join(project, '.one/native/macos/GoddardLinkProbe.app')} ${app}`
  await $`plutil -insert LSBackgroundOnly -bool YES ${plist}`
  await $`plutil -replace CFBundleIdentifier -string ${'dev.goddard.linkprobe.' + id} ${plist}`
  const types = JSON.stringify([{ CFBundleURLSchemes: [scheme] }])
  await $`plutil -insert CFBundleURLTypes -json ${types} ${plist}`
  await $`codesign --force --sign - --preserve-metadata=entitlements ${app}`

  writeFileSync(log, '')
  const launch = Bun.spawn(['open', '-g', '-n', '-W', '--stdout', log, '-a', app, cold], {
    timeout: 30000,
    stderr: 'inherit',
  })
  const events = () =>
    readFileSync(log, 'utf8')
      .split('\n')
      .filter((line) => line.startsWith('LINK_'))
  let sent = 0
  while (launch.exitCode === null && launch.signalCode === null) {
    const received = events().filter((line) => line.startsWith('LINK_RECEIVED'))
    if (sent < 2 && received.length > sent) {
      await $`open -g -a ${app} ${warm}`
      sent++
    }
    await Bun.sleep(100)
  }
  assert.equal(await launch.exited, 0)
  assert.deepEqual(events(), [
    `LINK_RECEIVED ${cold}`,
    `LINK_RECEIVED ${warm}`,
    `LINK_RECEIVED ${warm}`,
    'LINK_ACTIVE false',
  ])
  console.log('One kept the workspace mounted for a cold link and two identical warm links.')
} finally {
  rmSync(project, { recursive: true, force: true })
  rmSync(dir, { recursive: true, force: true })
}
