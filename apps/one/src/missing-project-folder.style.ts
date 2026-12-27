import { css } from '../styled-system/css/index.mjs'

export default {
  missingFolder: css({
    display: 'flex',
    alignItems: 'center',
    padding: '4px',
    color: 'var(--warning)',
    background: 'transparent',
    border: 0,
    borderRadius: '4px',
    _focusVisible: { outline: '2px solid var(--accent)' },
    _hover: { background: 'var(--selected)' },
  }),
}
