import { css } from '../styled-system/css/index.mjs'

const truncated = {
  minWidth: 0,
  flex: 1,
  overflow: 'hidden',
  whiteSpace: 'nowrap',
  textOverflow: 'ellipsis',
} as const
const hash = {
  fontFamily: 'var(--code-font-family, monospace)',
  color: 'var(--text-tertiary)',
} as const
const button = {
  display: 'flex',
  alignItems: 'center',
  gap: '6px',
  height: '34px',
  padding: 0,
  border: 0,
  background: 'transparent',
  color: 'inherit',
  fontWeight: 500,
  textAlign: 'left',
  _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
} as const

export default {
  card: css({
    width: '100%',
    minWidth: 0,
    border: '1px solid var(--hairline)',
    borderRadius: '15px',
    color: 'var(--text-secondary)',
    background: 'rgba(var(--neutral-rgb), 0.03)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(16px * var(--ui-font-scale, 1))',
    overflow: 'hidden',
  }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    gap: '6px',
    _hover: { background: 'var(--selected)' },
  }),
  disclosure: css({ ...button, flex: 1, minWidth: 0, paddingLeft: '12px' }),
  chevron: css({ ...button, paddingRight: '12px', color: 'var(--text-tertiary)' }),
  truncated: css(truncated),
  body: css({ borderTop: '1px solid var(--hairline)' }),
  commit: css({
    display: 'flex',
    gap: '8px',
    height: '31px',
    alignItems: 'center',
    padding: '0 12px',
  }),
  hash: css(hash),
  hashLink: css({
    ...button,
    ...hash,
    height: '100%',
    fontWeight: 400,
    _hover: { color: 'var(--accent)' },
  }),
  remainder: css({ ...truncated, color: 'var(--text-ghost)', fontWeight: 400 }),
  toggle: css({
    ...button,
    width: '100%',
    padding: '0 12px',
    borderTop: '1px solid var(--hairline)',
    _hover: { background: 'var(--selected)', color: 'var(--text)' },
  }),
}
