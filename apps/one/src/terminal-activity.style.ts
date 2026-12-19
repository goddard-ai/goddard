import { css } from '../styled-system/css/index.mjs'

export default {
  icon: css({ display: 'inline-flex', flex: 'none', marginLeft: 'auto', verticalAlign: 'middle' }),
  running: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
  failed: css({ color: 'var(--diff-remove)' }),
  unread: css({ width: '7px', height: '7px', borderRadius: '50%', background: 'var(--info)' }),
}
