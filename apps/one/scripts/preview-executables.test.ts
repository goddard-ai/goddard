import { expect, test } from 'bun:test'
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { previewExecutables } from './preview-executables'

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
