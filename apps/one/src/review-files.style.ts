import { css } from '../styled-system/css/index.mjs'

export default {
  files: css({ display: 'flex', flexDirection: 'column', maxHeight: '220px', overflowY: 'auto' }),
  row: css({
    display: 'flex',
    width: '100%',
    padding: '6px',
    border: 0,
    borderRadius: '5px',
    background: 'transparent',
    color: 'var(--text-secondary)',
    textAlign: 'left',
    overflow: 'hidden',
    whiteSpace: 'nowrap',
    textOverflow: 'ellipsis',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    '&[aria-current=true]': { background: 'var(--selected)' },
  }),
}
