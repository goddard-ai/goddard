import { css } from '../styled-system/css/index.mjs'

export default {
  button: css({
    width: '28px',
    height: '28px',
    flexShrink: 0,
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    borderRadius: '50%',
    background: 'transparent',
    color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)' },
    _active: { background: 'var(--hairline)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    '&[data-recording=true]': { color: 'var(--diff-remove)' },
  }),
  status: css({
    maxWidth: '180px',
    minWidth: 0,
    fontSize: 'calc(11.5px * var(--ui-font-scale, 1))',
    color: 'var(--text-secondary)',
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    '&[data-recording=true]': { color: 'var(--diff-remove)' },
  }),
}
