import { css } from '../styled-system/css/index.mjs'

export default {
  historyButton: css({
    display: 'grid',
    placeItems: 'center',
    width: '26px',
    height: '26px',
    padding: 0,
    border: 0,
    borderRadius: '8px',
    background: 'transparent',
    color: 'var(--text-tertiary)',
    _hover: { background: 'var(--selected)' },
    _disabled: { opacity: 0.35, background: 'transparent' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
