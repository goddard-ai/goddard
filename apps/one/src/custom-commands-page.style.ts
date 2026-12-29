import { css } from '../styled-system/css/index.mjs'

const card = {
  display: 'flex',
  alignItems: 'center',
  gap: '12px',
  width: '100%',
  borderRadius: '16px',
  padding: '12px 20px',
  background: 'var(--raised)',
  fontSize: '13px',
} as const
const control = {
  _hover: { background: 'var(--overlay)' },
  _focusVisible: { outline: '2px solid var(--accent)' },
} as const
export default {
  list: css({
    display: 'flex',
    flexDirection: 'column',
    marginTop: '15px',
    gap: '12px',
  }),
  card: css(card),
  editor: css({
    ...card,
    flexDirection: 'column',
    alignItems: 'stretch',
    paddingBlock: '15px',
  }),
  empty: css({
    ...card,
    flexDirection: 'column',
    gap: '4px',
    paddingBlock: '24px',
    color: 'var(--text-secondary)',
  }),
  add: css({
    ...card,
    ...control,
    color: 'var(--text-secondary)',
    gap: '10px',
  }),
  action: css({
    ...control,
    display: 'inline-flex',
    alignItems: 'center',
    justifyContent: 'center',
    minHeight: '26px',
    minWidth: '26px',
    paddingInline: '6px',
    borderRadius: '7px',
  }),
  actions: css({ display: 'flex', justifyContent: 'flex-end', gap: '8px' }),
  icon: css({
    flexShrink: 0,
    display: 'inline-block',
    color: 'var(--text-tertiary)',
  }),
  info: css({ minWidth: 0, flex: 1 }),
  hint: css({ fontSize: '12.5px', color: 'var(--text-tertiary)' }),
  preview: css({
    truncate: true,
    fontSize: '11.5px',
    fontFamily: 'monospace',
    marginTop: '3px',
    color: 'var(--text-tertiary)',
  }),
  badge: css({
    fontSize: '11px',
    color: 'var(--text-secondary)',
    background: 'var(--overlay)',
    borderRadius: '6px',
    padding: '2px 6px',
  }),

  fields: css({ display: 'flex', flexDirection: 'column', gap: '12px' }),
  field: css({ display: 'flex', flexDirection: 'column', gap: '4px' }),
  script: css({ minHeight: '100px', fontFamily: 'monospace' }),
  row: css({ display: 'flex', alignItems: 'center', gap: '8px' }),
  label: css({
    minWidth: 0,
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
  }),
}
