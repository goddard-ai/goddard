import { css } from '../styled-system/css/index.mjs'

export default {
  block: css({ position: 'relative' }),
  actions: css({
    position: 'absolute',
    top: '4px',
    right: '4px',
    display: 'flex',
    gap: '2px',
  }),
  tooltip: css({
    padding: '4px 6px',
    borderRadius: '5px',
    background: 'var(--raised)',
    color: 'var(--text)',
    fontSize: '11px',
  }),
  button: css({
    width: '24px',
    height: '24px',
    border: 'none',
    borderRadius: '5px',
    display: 'grid',
    placeItems: 'center',
    background: 'var(--raised)',
    color: 'var(--text-secondary)',
    _hover: { color: 'var(--text)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
