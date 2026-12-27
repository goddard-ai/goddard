import { css } from '../styled-system/css/index.mjs'

export default {
  files: css({
    display: 'flex',
    flexDirection: 'column',
    maxHeight: '160px',
    overflowY: 'auto',
    paddingY: '2px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
  }),
  file: css({
    flexShrink: 0,
    width: '100%',
    padding: '2px 8px',
    border: 0,
    background: 'transparent',
    textAlign: 'left',
    truncate: true,
    fontSize: 'calc(12px * var(--ui-font-scale, 1))',
    fontFamily: 'var(--code-font-family, monospace)',
    color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
  spacer: css({ flex: 1 }),
}
