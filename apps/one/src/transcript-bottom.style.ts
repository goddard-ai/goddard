import { css } from '../styled-system/css/index.mjs'

export default {
  button: css({
    position: 'absolute',
    bottom: '8px',
    left: '50%',
    marginLeft: '-16px',
    zIndex: 1,
    width: '32px',
    height: '32px',
    padding: 0,
    borderRadius: '50%',
    border: '1px solid rgba(var(--neutral-rgb), 0.2)',
    background: 'var(--composer)',
    boxShadow: '0 1px 2px rgba(0, 0, 0, 0.1)',
    color: 'var(--text)',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    cursor: 'default',
    _hover: { background: 'var(--raised)' },
    _active: { background: 'rgba(var(--neutral-rgb), 0.09)' },
    _focusVisible: { background: 'color-mix(in srgb, var(--accent) 12%, transparent)' },
  }),
}
