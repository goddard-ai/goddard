import { css } from '../styled-system/css/index.mjs'

const input = {
  minWidth: 0,
  border: 0,
  background: 'transparent',
  color: 'var(--text)',
  fontSize: 'calc(13.5px * var(--ui-font-scale, 1))',
  _focusVisible: { outline: '1px solid var(--accent)', outlineOffset: '-1px' },
} as const

export default {
  card: css({
    width: '480px',
    maxWidth: 'calc(100% - 48px)',
    maxHeight: 'calc(100% - 48px)',
    overflowY: 'auto',
    borderRadius: '21px',
    background: 'var(--composer)',
    color: 'var(--text)',
    boxShadow: '0 16px 40px rgba(0,0,0,.22)',
  }),
  icon: css({ width: '15px', height: '15px' }),
  spinner: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
  repo: css({ flex: 1, minWidth: 0, color: 'var(--text-tertiary)' }),
  title: css({
    ...input,
    width: '100%',
    padding: '10px 16px',
    fontSize: 'calc(14px * var(--ui-font-scale, 1))',
  }),
  body: css({
    ...input,
    width: '100%',
    minHeight: '96px',
    maxHeight: '260px',
    padding: '10px 16px',
    lineHeight: '20px',
  }),
  row: css({ display: 'flex', padding: '7px 16px', alignItems: 'center', gap: '10px' }),
  caption: css({
    flexShrink: 0,
    width: '74px',
    color: 'var(--text-tertiary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  }),
  field: css({ ...input, flex: 1 }),
}
