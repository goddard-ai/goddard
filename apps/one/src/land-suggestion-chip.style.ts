import { css } from '../styled-system/css/index.mjs'

export default {
  row: css({
    display: 'flex',
    alignItems: 'center',
    marginBottom: '6px',
    gap: '6px',
    flexWrap: 'wrap',
  }),
  chip: css({
    display: 'inline-flex',
    alignItems: 'center',
    gap: '5px',
    height: '24px',
    paddingInline: '9px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    background: 'var(--raised)',
    color: 'var(--text-secondary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    cursor: 'default',
    _hover: { background: 'color-mix(in srgb, var(--raised) 91%, var(--text))' },
    _focusVisible: { background: 'color-mix(in srgb, var(--accent) 12%, transparent)' },
  }),
  tooltip: css({
    padding: '6px 9px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    background: 'var(--raised)',
    color: 'var(--text-secondary)',
    fontSize: '12px',
  }),
  hint: css({ color: 'var(--text-tertiary)', fontSize: 'calc(11px * var(--ui-font-scale, 1))' }),
}
