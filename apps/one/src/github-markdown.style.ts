import { css } from '../styled-system/css/index.mjs'

export default {
  loading: css({
    width: '100%',
    height: '120px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    background: 'var(--inset)',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    gap: '8px',
    color: 'var(--text-tertiary)',
    fontSize: '12px',
  }),
  spinner: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
  image: css({ maxWidth: '100%', maxHeight: '320px', objectFit: 'contain', borderRadius: '10px' }),
  badge: css({
    background: 'transparent',
    maxWidth: '100%',
    border: 0,
    padding: 0,
    cursor: 'pointer',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  link: css({
    color: 'var(--accent)',
    background: 'transparent',
    border: 0,
    padding: 0,
    cursor: 'pointer',
    _hover: { textDecoration: 'underline' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
