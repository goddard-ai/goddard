import { css } from '../styled-system/css/index.mjs'
export default {
  button: css({
    width: '26px',
    height: '26px',
    flexShrink: 0,
    margin: '0 8px 8px',
    alignSelf: 'flex-end',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    color: 'var(--accent)',
    borderRadius: '8px',
    cursor: 'default',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  spin: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
}
