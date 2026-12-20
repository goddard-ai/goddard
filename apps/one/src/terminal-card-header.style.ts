import { css, cva } from '../styled-system/css/index.mjs'
export default {
  title: css({
    minWidth: 0,
    overflow: 'hidden',
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    color: 'var(--text)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    fontWeight: 500,
  }),
  location: css({
    minWidth: 0,
    overflow: 'hidden',
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    color: 'var(--text-secondary)',
    fontSize: 'calc(11px * var(--ui-font-scale, 1))',
    marginRight: 'auto',
  }),
  worktree: css({
    minWidth: 0,
    maxWidth: '140px',
    overflow: 'hidden',
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    color: 'var(--text-tertiary)',
    fontSize: 'calc(12px * var(--ui-font-scale, 1))',
  }),
  button: cva({
    base: {
      display: 'flex',
      alignItems: 'center',
      justifyContent: 'center',
      flexShrink: 0,
      width: '26px',
      height: '26px',
      borderRadius: '8px',
      border: 0,
      color: 'var(--text-tertiary)',
      background: 'transparent',
      _hover: { background: 'var(--selected)' },
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
    variants: {
      armed: {
        true: {
          background: 'var(--text)',
          color: 'var(--raised)',
          fontSize: '12px',
          fontWeight: 600,
        },
      },
    },
  }),
}
