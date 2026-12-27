import { css } from '../styled-system/css/index.mjs'

const row = {
  display: 'flex',
  alignItems: 'center',
  minWidth: 0,
  maxWidth: '100%',
  color: 'var(--text-tertiary)',
  fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  lineHeight: 'calc(16px * var(--ui-font-scale, 1))',
} as const
export default {
  center: css({ display: 'flex', justifyContent: 'center', minWidth: 0 }),
  pill: css({
    ...row,
    gap: '5px',
    padding: '4px 10px',
    borderRadius: '10px',
    background: 'rgba(var(--neutral-rgb), 0.035)',
  }),
  assistant: css({ ...row, gap: '6px', padding: '4px 0' }),
  icon: css({ flexShrink: 0 }),
  text: css({ minWidth: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }),
  link: css({
    color: 'inherit',
    textDecoration: 'underline',
    cursor: 'pointer',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  info: css({
    color: 'var(--text-secondary)',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    height: '20px',
    minWidth: '20px',
    padding: '0 3px',
    border: 0,
    background: 'transparent',
    flexShrink: 0,
    borderRadius: '999px',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
