import { css } from '../styled-system/css/index.mjs'

export default {
  tuning: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '8px',
    padding: '10px 20px',
    color: 'var(--text-secondary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  row: css({ display: 'flex', alignItems: 'center', gap: '12px' }),
  label: css({ width: '64px' }),
  slider: css({ width: '140px' }),
  value: css({ width: '32px', textAlign: 'right' }),
}
