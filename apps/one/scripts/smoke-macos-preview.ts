import { codeFaces, fontResources } from './bundled-fonts'
import { checkDistributionSignature, distributionOptions } from './preview-distribution'
import { checkMacOSMinimum, checkPreviewLibraries, previewDriver, previewExecutables, previewSwiftLibrary } from './preview-executables'
import { publishPreview } from './preview-archive'
import { previewVersion } from './preview-version'
import { cargoPackageVersion } from '../../../scripts/version'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { previewLinkScheme } from '../src/desktop-deep-link'
import { previewBuildOptions } from './daemon-build-profile'

const verifyExisting = process.argv[2] === '--verify'
const [output, ...args] = process.argv.slice(verifyExisting ? 3 : 2)
if (process.platform !== 'darwin' || !output)
  throw new Error('Usage on macOS: bun apps/one/scripts/smoke-macos-preview.ts [--verify] <preview.zip> [--release] [--outdir <dir>] [--distribution-team <team-id>]')
const { flags: profileArgs, team } = distributionOptions(args)
if (verifyExisting && profileArgs.includes('--outdir'))
  throw new Error('--verify reads the supplied archive directly. Omit --outdir.')
const { profile: { directory: profile }, bundle } = previewBuildOptions(
  profileArgs, fileURLToPath(new URL('../', import.meta.url)),
)
const fixture = await mkdtemp(join(tmpdir(), 'goddard-one-preview-'))
const unpacked = join(fixture, 'Relocated Preview')
const app = join(unpacked, 'Goddard.app')

async function run(executable: string, ...args: string[]) {
  const child = Bun.spawn([executable, ...args], { stdout: 'inherit', stderr: 'inherit' })
  if (await child.exited) throw new Error(`Preview check failed: ${executable}`)
}

async function checkRuntimeHost() {
  // Unix-domain socket paths are short even when the app is deeply nested.
  const root = await mkdtemp('/tmp/goddard-one-runtime-')
  const host = join(app, 'Contents/MacOS/waku-runtime-host')
  const endpoint = join(root, 'endpoint.json')
  const common = ['--namespace', 'one-preview-smoke', '--root', root]
  async function request(operation: string, ...args: string[]) {
    const child = Bun.spawn([host, operation, ...common, ...args], {
      env: { HOME: fixture, PATH: '/usr/bin:/bin' },
      stdout: 'pipe',
      stderr: 'ignore',
      signal: AbortSignal.timeout(15_000),
    })
    const [code, json] = await Promise.all([child.exited, new Response(child.stdout).text()])
    if (code !== 0) throw new Error(`The relocated runtime host could not ${operation}.`)
    return JSON.parse(json)
  }
  try {
    const started = await request('start')
    const status = await request('status')
    if (started.namespace !== 'one-preview-smoke' || !started.instance ||
        status.runtimeInstance !== started.instance || status.persistenceOk !== true ||
        !Array.isArray(status.sessions) || status.sessions.length)
      throw new Error('The relocated runtime host did not report a healthy empty instance.')
    const adopted = await request('start')
    if (adopted.instance !== started.instance || adopted.pid !== started.pid)
      throw new Error('Starting a second time did not adopt the existing runtime host.')
  } finally {
    if (existsSync(endpoint)) {
      await request('drain', '--policy', 'whenIdle')
      const deadline = Date.now() + 6000
      while (existsSync(endpoint) && Date.now() < deadline) await Bun.sleep(25)
      if (existsSync(endpoint)) throw new Error('The isolated runtime host did not stop.')
    }
    await rm(root, { recursive: true, force: true })
  }
}

async function checkBundledFonts(repository: string) {
  const contents = join(fixture, 'Font Probe.app/Contents')
  const fonts = join(contents, 'Resources/fonts')
  const binary = join(contents, 'MacOS/FontProbe')
  await mkdir(join(contents, 'MacOS'), { recursive: true })
  await mkdir(fonts, { recursive: true })
  for (const file of fontResources) {
    const bundled = await readFile(join(app, 'Contents/Resources/fonts', file))
    if (!bundled.equals(await readFile(join(repository, 'assets/fonts', file))))
      throw new Error(`The relocated preview contains a different ${file}.`)
    await writeFile(join(fonts, file), bundled)
  }
  const plist = join(contents, 'Info.plist')
  await writeFile(plist, JSON.stringify({
    CFBundleExecutable: 'FontProbe',
    CFBundleIdentifier: 'dev.goddard.one.font-fixture',
    CFBundlePackageType: 'APPL',
    LSBackgroundOnly: true,
    ATSApplicationFontsPath: 'fonts',
  }))
  await run('/usr/bin/plutil', '-convert', 'xml1', plist)
  const source = fileURLToPath(new URL('smoke-bundled-fonts.swift', import.meta.url))
  await run('/usr/bin/swiftc', source, '-o', binary)
  await run(binary, ...codeFaces)
}

async function verifyPreview(archive: string) {
  await run('/usr/bin/ditto', '-x', '-k', archive, unpacked)
  if (await readFile(join(app, 'Contents/Resources/goddard-daemon-profile'), 'utf8') !== profile)
    throw new Error(`Expected a ${profile}-profile daemon in the preview.`)
  const plist = join(app, 'Contents/Info.plist')
  const repository = fileURLToPath(new URL('../../../', import.meta.url))
  const version = await cargoPackageVersion(repository, 'waku')
  const fields = previewVersion(version, process.env.GODDARD_BUILD_NUMBER)
  for (const [key, value] of Object.entries({ ...fields, ATSApplicationFontsPath: 'fonts', CFBundleIconFile: 'AppIcon' })) {
    const field = Bun.spawnSync(['/usr/bin/plutil', '-extract', key, 'raw', '-o', '-', plist])
    if (field.exitCode !== 0 || field.stdout.toString().trim() !== value)
      throw new Error(`The relocated preview must have ${key} = ${value}.`)
  }
  const icon = profile === 'release' ? 'AppIcon.icns' : 'AppIconDev.icns'
  const packagedIcon = await readFile(join(app, 'Contents/Resources/AppIcon.icns'))
  if (!packagedIcon.equals(await readFile(join(repository, 'resources', icon))))
    throw new Error(`Expected the desktop ${icon} in the relocated ${profile} preview.`)
  await checkBundledFonts(repository)
  const schemes = Bun.spawnSync([
    '/usr/bin/plutil', '-extract', 'CFBundleURLTypes', 'json', '-o', '-', plist,
  ])
  const urlTypes = schemes.exitCode === 0 ? JSON.parse(schemes.stdout.toString()) : []
  const registeredSchemes = urlTypes.flatMap((entry: { CFBundleURLSchemes: string[] }) => entry.CFBundleURLSchemes)
  if (registeredSchemes.length !== 1 || registeredSchemes[0] !== previewLinkScheme)
    throw new Error('The preview must register only its dedicated URL scheme.')
  const bundleId = Bun.spawnSync([
    '/usr/libexec/PlistBuddy', '-c', 'Print CFBundleIdentifier', plist,
  ])
  const identity = bundleId.stdout.toString().trim()
  if (bundleId.exitCode !== 0 || !identity || ['org.goddardai.app', 'org.goddardai.app.debug'].includes(identity))
    throw new Error('The preview must have a separate bundle identity from the Rust desktop.')
  await run('/usr/bin/codesign', '--verify', '--deep', '--strict', app)
  const minimum = Bun.spawnSync([
    '/usr/bin/plutil', '-extract', 'LSMinimumSystemVersion', 'raw', '-o', '-', plist,
  ])
  if (minimum.exitCode !== 0) throw new Error('Missing preview LSMinimumSystemVersion.')
  const declared = minimum.stdout.toString().trim()
  const architecture = process.arch === 'x64' ? 'x86_64' : process.arch
  const helper = 'Helpers/One Computer Use.app'
  const helperId = Bun.spawnSync([
    '/usr/bin/plutil', '-extract', 'CFBundleIdentifier', 'raw', '-o', '-',
    join(app, 'Contents', helper, 'Contents/Info.plist'),
  ])
  if (helperId.exitCode !== 0 || helperId.stdout.toString().trim() !== identity + '.computer-use')
    throw new Error('The Computer Use helper must use the preview app identity.')
  const executables = [
    ...previewExecutables(app),
    previewDriver,
    previewSwiftLibrary,
    'PlugIns/ComposerTextView.bundle/Contents/MacOS/ComposerTextView',
    'PlugIns/Trackpad.bundle/Contents/MacOS/Trackpad',
    'PlugIns/VoiceConsent.bundle/Contents/MacOS/VoiceConsent',
  ]
  const sandbox = join(app, 'Contents/Resources/shuru')
  for (const executable of executables) {
    const path = join(app, 'Contents', executable)
    const result = Bun.spawnSync(['/usr/bin/lipo', '-verify_arch', architecture, path])
    if (result.exitCode !== 0)
      throw new Error(`The preview executable ${executable} is missing the ${architecture} slice.`)
    const build = Bun.spawnSync(['/usr/bin/xcrun', 'vtool', '-arch', architecture, '-show-build', path])
    if (build.exitCode !== 0) throw new Error(`Could not inspect the deployment target for ${executable}.`)
    checkMacOSMinimum(executable, build.stdout.toString(), declared)
    const commands = Bun.spawnSync(['/usr/bin/otool', '-arch', architecture, '-l', path])
    if (commands.exitCode !== 0) throw new Error('Could not inspect libraries for ' + executable)
    checkPreviewLibraries(executable, commands.stdout.toString())
    if (team) checkDistributionSignature(path, team)
    else await run('/usr/bin/codesign', '--verify', '--strict', path)
  }
  if (team) {
    await run('/usr/bin/xcrun', 'stapler', 'validate', app)
    await run('/usr/sbin/spctl', '--assess', '--type', 'execute', '--verbose=2', app)
  }
  const composerCheck = join(fixture, 'check-composer-host')
  await run('/usr/bin/xcrun', 'clang', '-fobjc-arc', '-framework', 'AppKit',
    fileURLToPath(new URL('smoke-composer-host.m', import.meta.url)), '-o', composerCheck)
  await run(composerCheck, join(app, 'Contents/PlugIns/ComposerTextView.bundle'))
  const pointerCheck = join(fixture, 'check-pointer-navigation')
  await run('/usr/bin/xcrun', 'clang', '-fobjc-arc', '-framework', 'AppKit',
    fileURLToPath(new URL('smoke-pointer-navigation.m', import.meta.url)), '-o', pointerCheck)
  await run(pointerCheck, app)
  const consentCheck = join(fixture, 'check-voice-consent')
  await run('/usr/bin/xcrun', 'clang', '-fobjc-arc', '-framework', 'Foundation',
    fileURLToPath(new URL('smoke-voice-consent.m', import.meta.url)), '-o', consentCheck)
  await run(consentCheck, join(app, 'Contents/PlugIns/VoiceConsent.bundle'))
  for (const key of ['NSMicrophoneUsageDescription', 'NSSpeechRecognitionUsageDescription']) {
    const usage = Bun.spawnSync(['/usr/bin/plutil', '-extract', key, 'raw', '-o', '-', plist])
    if (usage.exitCode !== 0 || !usage.stdout.toString().trim())
      throw new Error('The preview is missing ' + key)
  }
  function requireEntitlement(path: string, name: string) {
    const signature = Bun.spawnSync([
      '/usr/bin/codesign', '--display', '--entitlements', '-', '--xml', path,
    ])
    const entitlements = Bun.spawnSync(
      ['/usr/bin/plutil', '-convert', 'json', '-o', '-', '-'],
      { stdin: signature.stdout },
    )
    if (signature.exitCode !== 0 || entitlements.exitCode !== 0 ||
        JSON.parse(entitlements.stdout.toString())?.[name] !== true)
      throw new Error(`Missing ${name} entitlement for ${path}.`)
  }
  requireEntitlement(app, 'com.apple.security.device.audio-input')
  if (existsSync(sandbox)) requireEntitlement(sandbox, 'com.apple.security.virtualization')
  const agent = Bun.spawnSync([join(app, 'Contents/Resources/goddard-agent'), '--help'], {
    env: { HOME: fixture, PATH: '/usr/bin:/bin' },
  })
  if (agent.exitCode !== 0 || !agent.stdout.toString().includes('goddard-agent'))
    throw new Error('The relocated agent did not return its CLI help.')
  const terminalPath = join(app, 'Contents/Resources/terminal/index.html')
  const terminal = await readFile(terminalPath, 'utf8')
  if (!terminal.includes('terminalWrite') || !terminal.includes('terminalRestore'))
    throw new Error('The relocated preview is missing its terminal renderer.')
  const embeddedWasm = terminal.match(/window\.terminalWasm='data:application\/wasm;base64,([A-Za-z0-9+/=]+)'/)?.[1]
  const expectedWasm = await readFile(fileURLToPath(import.meta.resolve('@wterm/ghostty/ghostty-vt.wasm')))
  if (!embeddedWasm || !Buffer.from(embeddedWasm, 'base64').equals(expectedWasm))
    throw new Error('The relocated terminal renderer does not contain the pinned Ghostty module.')
  await run('/usr/bin/swift', fileURLToPath(new URL('smoke-terminal-webkit.swift', import.meta.url)), terminalPath)
  const bootstrapPath = join(app, 'Contents/Resources/ssh/bootstrap.json')
  const bootstrap = JSON.parse(await readFile(bootstrapPath, 'utf8'))
  if (bootstrap.version !== version || typeof bootstrap.script !== 'string' ||
      !bootstrap.script.includes('%VERSION%') || !bootstrap.script.includes('%PROTOCOL%'))
    throw new Error('The relocated preview is missing its SSH bootstrap.')
  await checkRuntimeHost()
  await run(process.execPath, fileURLToPath(new URL('smoke-macos-daemon.ts', import.meta.url)), app)
}

try {
  if (verifyExisting) await verifyPreview(resolve(output))
  else await publishPreview(resolve(output), async (archive) => {
    await run('/usr/bin/ditto', '-c', '-k', '--keepParent', bundle, archive)
    await verifyPreview(archive)
  })
} finally {
  await rm(fixture, { recursive: true, force: true })
}
