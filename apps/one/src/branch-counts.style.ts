import { css } from '../styled-system/css/index.mjs'

const count = {
  flexShrink: 0,
  display: 'flex',
  alignItems: 'center',
  gap: '2px',
  color: 'var(--text-tertiary)',
} as const

export default {
  history: css({ ...count, fontSize: 'calc(11px * var(--ui-font-scale, 1))' }),
  picker: css({ ...count, fontSize: 'calc(12px * var(--ui-font-scale, 1))' }),
}
