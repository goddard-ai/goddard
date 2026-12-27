import { css } from '../styled-system/css/index.mjs'

const row = {
  display: 'flex',
  alignItems: 'center',
  minWidth: 0,
  gap: '8px',
  color: 'var(--text-secondary)',
  lineHeight: 'calc(16px * var(--ui-font-scale, 1))',
} as const

const button = {
  ...row,
  border: '0',
  padding: '0',
  background: 'transparent',
  cursor: 'default',
  textAlign: 'left',
  _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
} as const

export default {
  fold: css({ ...row, height: '24px', gap: '10px' }),
  divider: css({ height: '1px', flex: 1, background: 'var(--hairline)' }),
  foldButton: css({
    ...button,
    height: '24px',
    padding: '0 2px',
    gap: '5px',
    flexShrink: 0,
    fontSize: 'calc(13.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(18px * var(--ui-font-scale, 1))',
    fontWeight: 500,
    color: 'var(--text-tertiary)',
  }),
  group: css({
    ...button,
    width: '100%',
    height: '26px',
    gap: '6px',
    fontWeight: '500',
    _hover: { color: 'var(--text)' },
  }),
  row: css({ ...row, paddingInline: '8px', height: '28px' }),
  toggle: css({ ...button, height: '100%', flex: '1', _hover: { color: 'var(--text)' } }),
  linkedToggle: css({ ...button, height: '100%', flexShrink: 0, _hover: { color: 'var(--text)' } }),
  linkedLabel: css({ ...row, flexShrink: 0 }),
  itemDetail: css({
    flex: 1,
    minWidth: 0,
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
  }),
  label: css({ ...row, flex: '1' }),
  action: css({ fontWeight: '600', flexShrink: 0 }),
  detail: css({ minWidth: 0, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }),
  icon: css({ color: 'var(--text-tertiary)', flexShrink: 0 }),
  failed: css({ color: 'var(--diff-remove)', flexShrink: 0 }),
  running: css({
    background: 'var(--accent)',
    borderRadius: '50%',
    width: '5px',
    height: '5px',
    flexShrink: 0,
  }),
}
