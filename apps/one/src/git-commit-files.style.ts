import { css } from '../styled-system/css/index.mjs'
export default {
  header: css({
    display: 'flex',
    width: '100%',
    minWidth: 0,
    height: '26px',
    padding: '0 6px 0 12px',
    alignItems: 'center',
    gap: '8px',
    border: 0,
    borderBottom: '1px solid var(--hairline)',
    background: 'var(--selected)',
    color: 'var(--text-secondary)',
    fontFamily: 'var(--ui-font-family, -apple-system, sans-serif)',
    fontSize: '12.5px',
    fontWeight: 500,
    _hover: { background: 'var(--raised)' },
    textAlign: 'left',
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
}
