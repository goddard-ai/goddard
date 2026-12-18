import { css } from '../styled-system/css/index.mjs'

export default {
  slot: css({
    display: 'flex',
    flex: 'none',
    width: '20px',
    height: '18px',
    alignItems: 'center',
    justifyContent: 'center',
    color: 'var(--text-tertiary)',
  }),
  waiting: css({ color: 'var(--accent)' }),
  failed: css({ color: 'var(--error, #d34d4d)' }),
  landed: css({ color: 'var(--diff-add)' }),
  unread: css({ width: '7px', height: '7px', borderRadius: '50%', background: 'var(--accent)' }),
  spinning: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
}
