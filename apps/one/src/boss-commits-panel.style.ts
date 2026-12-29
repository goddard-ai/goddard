import { css } from '../styled-system/css/index.mjs'
const line = { display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0 } as const
export default {
  feed: css({ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column', paddingInline: '12px' }),
  filters: css({ ...line, paddingBottom: '8px' }),
  row: css({
    display: 'block',
    width: '100%',
    textAlign: 'left',
    padding: '6px 10px',
    fontSize: '13px',
    lineHeight: '17px',
    '&[data-divider=true]': { borderTop: '1px solid var(--hairline)' },
    _hover: { background: 'var(--overlay)' },
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
  meta: css({
    ...line,
    fontSize: '11px',
    lineHeight: '14px',
    color: 'var(--text-secondary)',
    '& svg': { flexShrink: 0 },
  }),
  project: css({ ...line, gap: '5px' }),
  name: css({ truncate: true }),
  age: css({ marginLeft: 'auto' }),
  added: css({ color: 'var(--diff-add)' }),
  removed: css({ color: 'var(--diff-remove)' }),
  feedback: css({ padding: '10px', fontSize: '13px', color: 'var(--text-secondary)' }),
  picker: css({
    maxWidth: '45%',
    truncate: true,
    padding: '5px 8px',
    borderRadius: '6px',
    fontSize: '12px',
    background: 'var(--overlay)',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
