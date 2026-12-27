import { css } from '../styled-system/css/index.mjs'

export default {
  top: css({
    position: 'relative',
    flexShrink: 0,
    minHeight: 0,
    display: 'flex',
    flexDirection: 'column',
    borderBottom: '1px solid var(--hairline)',
  }),
  scroll: css({ minHeight: 0, flex: 1, overflowY: 'auto' }),
  divider: css({
    position: 'absolute',
    bottom: '-5px',
    height: '10px',
    width: '100%',
    left: 0,
    zIndex: 2,
    touchAction: 'none',
    cursor: 'row-resize',
    '&:hover > div, &:active > div, &:focus-visible > div': { background: 'var(--accent)' },
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
  line: css({
    height: '2px',
    width: '100%',
    position: 'absolute',
    top: '4px',
    pointerEvents: 'none',
  }),
}
