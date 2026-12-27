import { css } from '../styled-system/css/index.mjs'

export default {
  button: css({
    display: 'flex',
    flexShrink: 0,
    alignItems: 'center',
    height: '28px',
    padding: '0 7px',
    marginRight: '8px',
    gap: '6px',
    border: 0,
    borderRadius: '9px',
    background: 'transparent',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    fontWeight: 500,
    _hover: { background: 'var(--raised)' },
    _active: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  additions: css({ color: 'var(--diff-add)' }),
  deletions: css({ color: 'var(--diff-remove)' }),
}
