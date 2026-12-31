import { css } from '../styled-system/css/index.mjs'

const button = {
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'center',
  cursor: 'default',
  padding: '0',
  _hover: { background: 'var(--selected)' },
  _focusVisible: { outline: '2px solid var(--accent)' },
} as const
export default {
  pending: css({
    ...button,
    gap: '6px',
    height: '27px',
    paddingInline: '6px',
    borderRadius: '10px',
    color: 'var(--text-ghost)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    whiteSpace: 'nowrap',
  }),
  spin: css({
    display: 'flex',
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
  controls: css({ display: 'flex', gap: '2px', alignItems: 'center' }),
  transport: css({
    _disabled: { opacity: 0.4 },
    ...button,
    width: '24px',
    height: '24px',
    borderRadius: '8px',
    background: 'var(--raised)',
    color: 'var(--text-secondary)',
  }),
  remaining: css({
    fontSize: 'calc(11px * var(--ui-font-scale, 1))',
    paddingInline: '5px',
    color: 'var(--text-tertiary)',
  }),
}
