import { css } from '../styled-system/css/index.mjs'
const focus = {
  _focusVisible: { outline: '2px solid var(--accent)' },
  _hover: { background: 'var(--selected)' },
} as const
export default {
  banner: css({
    display: 'flex',
    alignItems: 'center',
    gap: '8px',
    paddingInline: '12px',
    height: '28px',
    flexShrink: 0,
    background: 'var(--selected)',
    borderBottom: '1px solid var(--hairline)',
    color: 'var(--text-secondary)',
    fontSize: 'calc(11.5px * var(--ui-font-scale, 1))',
  }),
  label: css({ flex: 1, minWidth: 0, textAlign: 'left' }),
  stop: css({
    ...focus,
    height: '20px',
    paddingInline: '8px',
    borderRadius: '6px',
    color: 'var(--text-tertiary)',
    cursor: 'default',
  }),
  hint: css({
    marginTop: '4px',
    marginLeft: '12px',
    fontSize: '11.5px',
    color: 'var(--text-tertiary)',
  }),
  session: css({
    ...focus,
    display: 'flex',
    alignItems: 'center',
    marginTop: '2px',
    marginLeft: '12px',
    padding: '3px 6px',
    borderRadius: '6px',
    gap: '8px',
    cursor: 'default',
    fontSize: '12px',
    color: 'var(--text-secondary)',
  }),
  status: css({ fontSize: '10.5px', color: 'var(--text-tertiary)' }),
}
