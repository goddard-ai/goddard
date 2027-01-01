import { defineConfig } from '@pandacss/dev'
import { pandaPreset } from 'onyxia/pandacss/preset'

export default defineConfig({
  presets: ['@pandacss/preset-base', '@pandacss/preset-panda', pandaPreset],
  utilities: {
    extend: {
      // One accepts user-select but rejects Panda's extra -webkit-user-select.
      userSelect: { transform: (value) => ({ userSelect: value }) },
    },
  },
  include: ['./app/**/*.{ts,tsx}', './src/**/*.{ts,tsx}'],
  outdir: 'styled-system',
  cssVarRoot: ':where(:root)',
  outExtension: 'mjs',
  forceImportExtension: true,
})
