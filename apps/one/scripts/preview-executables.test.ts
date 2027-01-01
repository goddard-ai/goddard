import { execFileSync, spawnSync } from 'node:child_process'
import { expect, test } from 'bun:test'
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  renameSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import {
  checkMacOSMinimum,
  checkPreviewLibraries,
  previewExecutables,
  previewNativeModules,
  previewSignatureRequirement,
} from './preview-executables'

test.skipIf(process.platform !== 'darwin')(
  'relocated preview requires runnable programs and correct app entry points',
  () => {
    const app = mkdtempSync(join(tmpdir(), 'Relocated Preview '))
    const contents = join(app, 'Contents')
    const helper = join(contents, 'Helpers/One Computer Use.app/Contents')
    function entryPoint(root: string, name: string) {
      writeFileSync(
        join(root, 'Info.plist'),
        `<plist version="1.0"><dict><key>CFBundleExecutable</key><string>${name}</string></dict></plist>`,
      )
    }
    try {
      for (const root of [contents, helper]) mkdirSync(join(root, 'MacOS'), { recursive: true })
      mkdirSync(join(contents, 'Resources'))
      entryPoint(contents, 'One')
      entryPoint(helper, 'One Computer Use')
      const programs = [
        'MacOS/One',
        'MacOS/goddard-daemon',
        'MacOS/waku-runtime-host',
        'MacOS/goddard-phonon',
        'Resources/goddard-agent',
        'Resources/goddard_js_repl',
        'Helpers/One Computer Use.app/Contents/MacOS/One Computer Use',
      ]
      for (const program of programs) writeFileSync(join(contents, program), '', { mode: 0o755 })
      expect(previewExecutables(app)).toEqual(programs)
      programs.push('Resources/shuru')
      writeFileSync(join(contents, 'Resources/shuru'), '', { mode: 0o755 })
      expect(previewExecutables(app)).toEqual(programs)
      for (const program of programs) {
        chmodSync(join(contents, program), 0o644)
        expect(() => previewExecutables(app)).toThrow(program)
        chmodSync(join(contents, program), 0o755)
      }
      entryPoint(helper, 'One')
      expect(() => previewExecutables(app)).toThrow('CFBundleExecutable to be One Computer Use')
      entryPoint(helper, 'One Computer Use')
      entryPoint(contents, 'goddard-daemon')
      expect(() => previewExecutables(app)).toThrow('CFBundleExecutable to be One in')
    } finally {
      rmSync(app, { recursive: true, force: true })
    }
  },
)

test.skipIf(process.platform !== 'darwin')(
  'relocated libraries and plug-ins must load the inspected files from inside the preview',
  () => {
    const root = mkdtempSync(join(tmpdir(), 'Moved Preview '))
    const app = join(root, 'Goddard.app')
    const contents = join(app, 'Contents')
    const modules = [
      'Helpers/One Computer Use.app/Contents/Frameworks/libcua_driver_sdk.dylib',
      'Frameworks/OneSwiftPackages.dylib',
    ]
    function plugin(name: string, entry = name, id = name.toLowerCase()) {
      const directory = join(contents, 'PlugIns', name + '.bundle', 'Contents')
      writeFileSync(
        join(directory, 'Info.plist'),
        `<plist version="1.0"><dict>
        <key>CFBundleExecutable</key><string>${entry}</string>
        <key>CFBundleIdentifier</key><string>ai.goddard.desktop.${id}</string>
      </dict></plist>`,
      )
    }
    try {
      const names = ['ComposerTextView', 'Trackpad', 'VoiceConsent']
      for (const name of names) modules.push(`PlugIns/${name}.bundle/Contents/MacOS/${name}`)
      for (const file of modules) {
        mkdirSync(dirname(join(contents, file)), { recursive: true })
        writeFileSync(join(contents, file), '')
      }
      for (const name of names) plugin(name)
      expect(previewNativeModules(app)).toEqual(modules)
      plugin('Trackpad', 'Other')
      expect(() => previewNativeModules(app)).toThrow('CFBundleExecutable')
      plugin('Trackpad', 'Trackpad', 'voiceconsent')
      expect(() => previewNativeModules(app)).toThrow('CFBundleIdentifier')
      plugin('Trackpad')
      for (const relative of [
        ...modules,
        'Frameworks',
        'PlugIns',
        'PlugIns/Trackpad.bundle/Contents/Info.plist',
      ]) {
        const path = join(contents, relative)
        const external = join(root, 'external')
        renameSync(path, external)
        symlinkSync(external, path)
        expect(() => previewNativeModules(app)).toThrow('self-contained')
        rmSync(path)
        renameSync(external, path)
      }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  },
)

test('preview cannot advertise an older macOS than its client or libraries support', () => {
  const build = '  cmd LC_BUILD_VERSION\n platform MACOS\n    minos 26.0\n      sdk 27.3\n'
  expect(() => checkMacOSMinimum('One', build, '26.0')).not.toThrow()
  expect(() => checkMacOSMinimum('One', build, '13.0')).toThrow('requires macOS 26.0')
  expect(() =>
    checkMacOSMinimum('OneSwiftPackages', build.replace('26.0', '26.0.1'), '26.0'),
  ).toThrow('26.0.1')
  expect(() => checkMacOSMinimum('One', build.replace('MACOS', 'IOS'), '26.0')).toThrow(
    'deployment target',
  )
  expect(() => checkMacOSMinimum('One', build, '')).toThrow('LSMinimumSystemVersion')
})

test('a matching plist and client cannot silently drop macOS 26.0 support', () => {
  for (const target of ['26.0.1', '26.1', '27.0']) {
    const build = `platform MACOS\nminos ${target}\n`
    expect(() => checkMacOSMinimum('One', build, target)).toThrow('must still run on macOS 26.0')
  }
  expect(() => checkMacOSMinimum('One', 'platform MACOS\nminos 13.0', '13.0')).not.toThrow()
})

test('relocated libraries resolve in the owning app and reject build-machine dependencies', () => {
  const helper = 'Helpers/One Computer Use.app/Contents/MacOS/One Computer Use'
  const fixture = (link: string, root = '@executable_path/../Frameworks') => `Load command 1
   cmd LC_LOAD_DYLIB
  name /usr/lib/libSystem.B.dylib (offset 24)
Load command 2
   cmd LC_LOAD_WEAK_DYLIB
  name ${link} (offset 24)
Load command 3
   cmd LC_RPATH
  path ${root} (offset 12)
`
  const check = (file: string, link: string, root?: string) =>
    checkPreviewLibraries(file, fixture(link, root))
  check(helper, '@rpath/libcua_driver_sdk.dylib')
  check('MacOS/One', '@loader_path/../Frameworks/OneSwiftPackages.dylib')
  check('MacOS/One', '/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation')
  for (const path of [
    '@rpath/libcua_driver_sdk.dylib',
    '@rpath/missing.dylib',
    '/opt/homebrew/lib/liblocal.dylib',
    '/usr/lib/../../tmp/private.dylib',
    '../outside.dylib',
  ]) {
    expect(() => check('MacOS/One', path)).toThrow('Unresolved library')
  }
  for (const root of ['/Users/build/Frameworks', '@loader_path/../../../../../outside', 'relative'])
    expect(() => check(helper, '@rpath/libcua_driver_sdk.dylib', root)).toThrow('search path')
  expect(() => checkPreviewLibraries('MacOS/One', '')).toThrow('Missing library commands')
})

test.skipIf(process.platform !== 'darwin')(
  'correctly signed daemon and agent cannot trade places in a preview',
  () => {
    const root = mkdtempSync(join(tmpdir(), 'Preview helpers '))
    const programs = [
      ['MacOS/goddard-daemon', 'ai.goddard.desktop.daemon'],
      ['Resources/goddard-agent', 'ai.goddard.desktop.agent'],
    ] as const
    try {
      for (const [program, identifier] of programs) {
        const file = join(root, identifier)
        copyFileSync('/usr/bin/true', file)
        chmodSync(file, 0o755)
        execFileSync(
          '/usr/bin/codesign',
          ['--force', '--sign', '-', '--identifier', identifier, file],
          { stdio: 'pipe' },
        )
        for (const [destination] of programs) {
          const requirement = previewSignatureRequirement(destination)
          const result = spawnSync('/usr/bin/codesign', [
            '--verify',
            '--strict',
            '-R=' + requirement,
            file,
          ])
          expect(result.status === 0).toBe(program === destination)
        }
      }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  },
)

test('only distribution builds replace the upstream sandbox runner signature', () => {
  expect(previewSignatureRequirement('Resources/shuru')).toBeUndefined()
  expect(previewSignatureRequirement('Resources/shuru', true)).toBe(
    'identifier "ai.goddard.desktop.shuru"',
  )
})
