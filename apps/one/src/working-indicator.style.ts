import { css } from '../styled-system/css/index.mjs'
const row = {
  display: 'flex',
  alignItems: 'center',
  height: '22px',
  gap: '8px',
  fontWeight: 500,
  color: 'var(--text-tertiary)',
  fontSize: 'calc(13.5px * var(--ui-font-scale, 1))',
  lineHeight: 'calc(18px * var(--ui-font-scale, 1))',
} as const
export default {
  row: css(row),
  fading: css({ ...row, animation: 'working-fade 300ms linear forwards' }),
}
