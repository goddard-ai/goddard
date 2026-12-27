import { css } from '../styled-system/css/index.mjs'

export default {
  section: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '8px',
    _empty: { display: 'none' },
  }),
  land: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    height: '28px',
    width: '100%',
    gap: '6px',
    paddingX: '10px',
    border: 0,
    borderRadius: '8px',
    cursor: 'default',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    color: 'var(--text-secondary)',
    background: 'var(--composer)',
    _hover: { background: 'var(--selected)' },
    _active: { opacity: 0.8 },
    _focusVisible: { outline: '2px solid var(--accent)' },
    _disabled: { color: 'var(--text-ghost)', background: 'transparent' },
  }),
  merge: css({ width: '12px', height: '12px', flexShrink: 0 }),
}
