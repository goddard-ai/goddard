import { expect, test } from 'bun:test'
import { buildComposerEditor } from './native-plugins'
import {
  composerEditorBindings,
  composerEditorLoad,
  type ComposerEditorEvent,
} from '../src/composer-editor'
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
      const listLoad = composerEditorLoad(
        5,
        {
          value: '8. logs\n9. info\n10. tail',
          start: 7,
          end: 7,
          pastes: [
            { start: 3, end: 7, revision: 'one' },
            { start: 11, end: 15, revision: 'two' },
          ],
        },
        'Message',
        true,
      )
      const bullet = '- item\n- '
      const nested = '- item\n  - '
      const bulletLoad = composerEditorLoad(
        9,
        { value: bullet, start: bullet.length, end: bullet.length },
        'Message',
        true,
      )
      const keys = (version: number, value: string) => ({
        kind: 'bindings',
        version,
        bindings: composerEditorBindings(value, value.length, value.length, []),
      })
      const check = Bun.spawnSync([binary, relocated, '--events'], {
        stdin: Buffer.from(
          JSON.stringify({
            load,
            listLoad,
            bulletLoad,
            outdent: keys(11, nested),
            backspace: keys(12, bullet),
          }),
        ),
      })
      if (check.exitCode !== 0) throw new Error(check.stderr.toString())
      const events: ComposerEditorEvent[] = JSON.parse(check.stdout.toString())
      expect(events.map((event) => [event.kind, event.version])).toEqual([
        ['mounted', 0],
        ['loaded', 1],
        ['preview', 1],
        ['hidePreview', 1],
        ['openPaste', 1],
        ['openPaste', 1],
        ['openPaste', 1],
        ['editPaste', 1],
        ['picker', 1],
        ['cut', 1],
        ['paste', 1],
        ['changed', 2],
        ['conflict', 2],
        ['changed', 3],
        ['composing', 3],
        ['changed', 4],
        ['changed', 5],
        ['return', 5],
        ['loaded', 6],
        ['changed', 7],
        ['changed', 8],
        ['selection', 8],
        ['return', 8],
        ['changed', 9],
        ['loaded', 10],
        ['changed', 11],
        ['changed', 12],
        ['changed', 13],
      ])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  },
  30000,
)
