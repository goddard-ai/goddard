import { expect, test } from 'bun:test'
import { existsSync } from 'node:fs'
import { fileTypeIcon } from './file-type-icon'

test('uses the desktop named-file precedence and extension mappings', () => {
  const cases: Record<string, string> = {
    'main.rs': 'rust',
    'Panel.tsx': 'react',
    'README.md': 'readme',
    'Dockerfile.dev': 'docker',
    'bun.lock': 'bun',
    'pnpm-lock.yaml': 'pnpm',
    'vite.config.ts': 'vite',
    'unknown.data': 'file',
    'button.stories.tsx': 'storybook',
    '.env.production': 'settings',
    'next-env.d.ts': 'next',
    'picture.svg': 'svg',
    'archive.tar.gz': 'zip',
    '.hidden': 'file',
    'values.yaml': 'helm',
  }
  for (const [name, icon] of Object.entries(cases)) {
    expect(fileTypeIcon(name)).toBe(icon)
    expect(existsSync(new URL(`../public/file-types/${icon}.png`, import.meta.url))).toBe(true)
  }
})
