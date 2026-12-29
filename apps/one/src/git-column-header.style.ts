import { css } from '../styled-system/css/index.mjs'

export default {
  flexible: css({
    flex: 1,
    minWidth: 0,
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
  }),
  column: css({
    position: 'relative',
    flexShrink: 0,
    height: '100%',
    display: 'flex',
    alignItems: 'center',
  }),
  label: css({ minWidth: 0, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }),
  handle: css({
    position: 'absolute',
    top: 0,
    right: '-4.5px',
    width: '9px',
    height: '100%',
    cursor: 'col-resize',
    touchAction: 'none',
    display: 'flex',
    justifyContent: 'center',
    zIndex: 1,
    '&:hover > div, &:active > div, &:focus-visible > div': { background: 'var(--accent)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  bar: css({ width: '1.5px', height: '100%', borderRadius: '1px', pointerEvents: 'none' }),
}
