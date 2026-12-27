import { css } from '../styled-system/css/index.mjs'

const action = {
  height: '26px',
  borderRadius: '9px',
  fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  cursor: 'default',
  _focusVisible: { outline: '2px solid var(--accent)' },
} as const

export default {
  editor: css({
    display: 'flex',
    flexDirection: 'column',
    width: '100%',
    maxWidth: '540px',
    borderRadius: '15px',
    background: 'var(--raised)',
    padding: '9px 12px 8px',
  }),
  input: css({
    width: '100%',
    minHeight: '36px',
    fieldSizing: 'content',
    fontSize: 'calc(14px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(24px * var(--ui-font-scale, 1))',
    padding: 0,
    border: 0,
    background: 'transparent',
    color: 'var(--text)',
  }),
  actions: css({ display: 'flex', marginTop: '7px', gap: '6px', justifyContent: 'flex-end' }),
  cancel: css({
    ...action,
    padding: '0 10px',
    border: '1px solid var(--hairline)',
    background: 'rgba(var(--neutral-rgb), 0.05)',
    color: 'var(--text-secondary)',
    _hover: { background: 'rgba(var(--neutral-rgb), 0.09)' },
  }),
  send: css({
    ...action,
    padding: '0 11px',
    border: 0,
    background: 'var(--inverse)',
    color: 'var(--on-inverse)',
    fontWeight: 500,
    _hover: { opacity: 0.9 },
    _disabled: { background: 'rgba(var(--neutral-rgb), 0.09)', color: 'var(--text-ghost)' },
  }),
}
