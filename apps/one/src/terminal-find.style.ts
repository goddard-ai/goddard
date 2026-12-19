import { css, cva } from '../styled-system/css/index.mjs'
export default {
  bar: css({
    display: 'flex',
    alignItems: 'center',
    flexShrink: 0,
    gap: '4px',
    padding: '4px 8px',
    borderBottom: '1px solid var(--hairline)',
    background: 'var(--raised)',
  }),
  input: css({
    flex: 1,
    minWidth: 0,
    padding: '5px 7px',
    border: '1px solid var(--hairline)',
    borderRadius: '6px',
    background: 'transparent',
    color: 'var(--text)',
    fontSize: 'calc(12px * var(--ui-font-scale, 1))',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  count: css({
    whiteSpace: 'nowrap',
    color: 'var(--text-secondary)',
    fontSize: 'calc(11px * var(--ui-font-scale, 1))',
  }),
  button: cva({
    base: {
      display: 'flex',
      alignItems: 'center',
      justifyContent: 'center',
      width: '24px',
      height: '24px',
      border: 0,
      borderRadius: '4px',
      background: 'transparent',
      color: 'var(--text-secondary)',
      _hover: { background: 'var(--selected)' },
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
}
