import { expect, test } from 'bun:test'
import { buildComposerEditor } from './native-plugins'
import { composerEditorLoad, type ComposerEditorEvent } from '../src/composer-editor'
import { mkdtempSync, rmdirSync, unlinkSync, existsSync, renameSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { copyComposerPastes, pasteComposerPastes } from '../src/composer-clipboard'
import { splicePastes } from '../src/composer-inline-pastes'
import { prepareComposerSubmission } from '../src/composer-submission'

test.skipIf(process.platform !== 'darwin')(
  'offscreen AppKit editor round-trips One paste identities, UTF-16 selections, undo, clipboard and marked input',
  () => {
    const dir = mkdtempSync(join(tmpdir(), 'one-composer-'))
    const binary = join(dir, 'check')
    try {
      const compile = Bun.spawnSync([
        '/usr/bin/xcrun',
        'clang',
        '-Wall',
        '-Werror',
        '-fobjc-arc',
        '-framework',
        'AppKit',
        join(import.meta.dir, '../native/ComposerTextView.m'),
        join(import.meta.dir, 'smoke-composer-editor.m'),
        '-o',
        binary,
      ])
      if (compile.exitCode !== 0) throw new Error(compile.stderr.toString())
      const first = 'first\n'.repeat(20)
      const second = '🎧'.repeat(1025)
      const text = '😀' + first + second + '!'
      const middle = 2 + first.length
      const end = middle + second.length
      const pastes = splicePastes(splicePastes([], 2, 2, middle, true), middle, middle, end, true)
      const atoms = prepareComposerSubmission(text, [], pastes).annotations!.atoms!
      const clip = copyComposerPastes(text, 0, text.length, pastes)!
      const input = {
        clipboard: { ...clip, checksum: Buffer.from(clip.checksum).toString('base64') },
        text,
        pastes: pastes.map((paste, index) => ({ ...paste, label: atoms[index].label })),
      }
      const check = Bun.spawnSync([binary], { stdin: Buffer.from(JSON.stringify(input)) })
      if (check.exitCode !== 0) throw new Error(check.stderr.toString())
      const { snapshot, clipboard } = JSON.parse(check.stdout.toString())
      expect(snapshot).toEqual({ text, pastes, start: 2, end })
      const restored = pasteComposerPastes(
        clipboard.fallback,
        clipboard.metadata,
        Uint8Array.from(Buffer.from(clipboard.checksum, 'base64')).buffer,
        null,
      )
      expect(restored?.text).toBe(text)
      expect(restored?.pastes.map(({ start, end }) => [start, end])).toEqual([
        [2, middle],
        [middle, end],
      ])
    } finally {
      if (existsSync(binary)) unlinkSync(binary)
      rmdirSync(dir)
    }
  },
  30000,
)

test.skipIf(process.platform !== 'darwin')(
  'relocated composer plug-in fences stale loads and emits only committed text across undo and IME',
  () => {
    const dir = mkdtempSync(join(tmpdir(), 'one-composer-host-'))
    try {
      const bundle = buildComposerEditor(dir, ['--force', '--sign', '-'])
      const relocated = join(dir, 'Relocated Composer.bundle')
      renameSync(bundle, relocated)
      const binary = join(dir, 'check-host')
      const compile = Bun.spawnSync([
        '/usr/bin/xcrun',
        'clang',
        '-Wall',
        '-Werror',
        '-fobjc-arc',
        '-framework',
        'AppKit',
        join(import.meta.dir, 'smoke-composer-host.m'),
        '-o',
        binary,
      ])
      if (compile.exitCode !== 0) throw new Error(compile.stderr.toString())
      const load = composerEditorLoad(
        0,
        {
          value: '😀logs!',
          start: 6,
          end: 6,
          pastes: [{ start: 2, end: 6, revision: 'paste', category: 'Logs' }],
        },
        'Message',
        true,
      )
      const check = Bun.spawnSync([binary, relocated, '--events'], {
        stdin: Buffer.from(JSON.stringify(load)),
      })
      if (check.exitCode !== 0) throw new Error(check.stderr.toString())
      const events: ComposerEditorEvent[] = JSON.parse(check.stdout.toString())
      expect(events.map((event) => [event.kind, event.version])).toEqual([
        ['mounted', 0],
        ['loaded', 1],
        ['changed', 2],
        ['conflict', 2],
        ['changed', 3],
        ['composing', 3],
        ['changed', 4],
        ['changed', 5],
      ])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  },
  30000,
)
