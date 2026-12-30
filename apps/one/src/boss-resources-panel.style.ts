import { css } from '../styled-system/css/index.mjs'

const column = { display: 'flex', flexDirection: 'column', minWidth: 0 } as const
const line = { display: 'flex', alignItems: 'center', minWidth: 0, gap: '5px' } as const
const summary = {
  ...line,
  width: '100%',
  padding: '7px 8px',
  textAlign: 'left',
  fontSize: '13px',
} as const
const border = '1px solid var(--hairline)'

export default {
  content: css({
    ...column,
    flex: 1,
    minHeight: 0,
    overflowY: 'auto',
    padding: '12px',
    gap: '12px',
    fontSize: '13px',
    overflowWrap: 'anywhere',
  }),
  group: css({ ...column, flexShrink: 0, gap: '5px' }),
  card: css({
    ...column,
    flexShrink: 0,
    border,
    borderRadius: '6px',
    background: 'var(--surface)',
    overflow: 'hidden',
  }),
  summary: css(summary),
  toggle: css({
    ...summary,
    _hover: { background: 'var(--overlay)' },
    _focusVisible: {
      background: 'var(--overlay-strong, var(--selected))',
      outline: '2px solid var(--accent)',
      outlineOffset: '-2px',
    },
  }),
  name: css({ flex: 1, minWidth: 0 }),
  heading: css({ fontWeight: 600 }),
  capacity: css({
    ...line,
    flexShrink: 0,
    gap: '4px',
    color: 'var(--text-secondary)',
    '& svg': { color: 'var(--danger)' },
  }),
  holder: css({ ...column, gap: '4px', padding: '8px', background: 'var(--inset)', borderTop: border }),
  pending: css({ ...column, padding: '8px' }),
  details: css({ ...line, gap: '6px', fontSize: '12px', color: 'var(--text-secondary)' }),
  device: css({ ...line, padding: '8px', gap: '6px' }),
  message: css({ color: 'var(--text-secondary)' }),
  clear: css({
    alignSelf: 'flex-end',
    border,
    borderRadius: '4px',
    padding: '4px 6px',
    fontSize: '13px',
    _hover: { background: 'var(--overlay)' },
    _focusVisible: { borderColor: 'var(--accent)' },
  }),
  stop: css({ fontWeight: 500, color: 'var(--danger)' }),
}
