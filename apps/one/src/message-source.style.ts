import { css } from '../styled-system/css/index.mjs'

const source = {
  display: 'flex',
  alignItems: 'center',
  gap: '5px',
  marginBottom: '3px',
  fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
  lineHeight: 'normal',
  color: 'var(--text-tertiary)',
} as const
const chip = {
  ...source,
  gap: '4px',
  padding: '2px 7px',
  border: '0',
  borderRadius: '999px',
  background: 'var(--selected)',
} as const
const focus = { outline: '2px solid var(--accent)', outlineOffset: '1px' } as const

export default {
  chip: css(chip),
  link: css({ ...chip, cursor: 'pointer', _focusVisible: focus }),
  named: css(source),
  avatar: css({
    width: '18px',
    height: '18px',
    '&[data-intro=true]': { width: '28px', height: '28px', flexShrink: 0 },
    '&[data-sidebar=true]': { width: '24px', height: '24px', flexShrink: 0 },
    borderRadius: '6px',
    '&[data-circle=true]': { borderRadius: '50%' },
  }),
  initial: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '18px',
    height: '18px',
    '&[data-intro=true]': { width: '28px', height: '28px', flexShrink: 0 },
    '&[data-sidebar=true]': { width: '24px', height: '24px', flexShrink: 0 },
    background: 'var(--selected)',
    borderRadius: '6px',
    '&[data-circle=true]': { borderRadius: '50%' },
  }),
  automatic: css({ ...source, gap: '8px' }),
  disable: css({
    color: 'var(--accent)',
    cursor: 'pointer',
    padding: '3px 6px',
    border: '0',
    borderRadius: '5px',
    background: 'transparent',
    fontSize: 'inherit',
    _hover: { background: 'var(--selected)' },
    _focusVisible: focus,
  }),
}
