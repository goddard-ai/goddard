import { css } from '../styled-system/css/index.mjs'

const column = { display: 'flex', flexDirection: 'column', gap: '10px' } as const
const row = { display: 'flex', alignItems: 'center', gap: '10px', flexWrap: 'wrap' } as const
const panel = {
  ...column,
  background: 'var(--raised)',
  borderRadius: '16px',
  padding: '14px 20px',
} as const
const focus = { outline: '2px solid var(--accent)' }
export default {
  page: css({
    ...column,
    marginTop: '15px',
    fontSize: '12.5px',
    color: 'var(--text-secondary)',
    lineHeight: '18px',
    '& strong': { color: 'var(--text)', fontWeight: '500' },
    '& [data-service]': { display: 'flex', color: 'var(--text)' },
    '& [data-service="atlassian"]': { color: '#2684ff' },
    '& [data-service="clickup"]': { color: '#7b68ee' },
    '& [data-service="figma"]': { color: '#f24e1e' },
    '& [data-service="linear"]': { color: '#5e6ad2' },
    '& [data-service="monday"]': { color: '#ff3d57' },
    '& [data-service="sentry"]': { color: '#6c5fc7' },
    '& [data-service="stripe"]': { color: '#635bff' },
    '& [data-service="supabase"]': { color: '#3ecf8e' },
  }),
  card: css(panel),
  row: css(row),
  details: css({ flex: '1', minWidth: 0, overflowWrap: 'anywhere' }),
  status: css({
    marginLeft: '8px',
    fontSize: '11.5px',
    color: 'var(--text-tertiary)',
    '&[data-auth="connected"]': { color: 'var(--diff-add)' },
    '&[data-auth="needsAuth"]': { color: 'var(--warning)' },
  }),
  form: css(column),
  field: css({ ...column, gap: '5px' }),
  actions: css({ ...row, justifyContent: 'flex-end' }),
  button: css({
    height: '25px',
    paddingInline: '9px',
    borderRadius: '8px',
    fontSize: '12.5px',
    border: '1px solid var(--border-strong, var(--hairline))',
    color: 'var(--text-secondary)',
    background: 'transparent',
    _hover: { background: 'var(--selected)' },
    _focusVisible: focus,
    _disabled: { opacity: 0.5 },
    '&[aria-pressed]': {
      height: '22px',
      paddingInline: '8px',
      borderRadius: '999px',
      fontSize: '11.5px',
    },
    '&[aria-pressed="true"]': {
      color: 'var(--accent)',
      borderColor: 'var(--accent)',
      background: 'color-mix(in srgb, var(--accent) 12%, transparent)',
    },
  }),
  input: css({
    width: '100%',
    padding: '6px 9px',
    color: 'var(--text)',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    _focusVisible: focus,
  }),
  dialog: css({
    ...panel,
    width: '390px',
    maxWidth: '90%',
    fontSize: '13px',
    color: 'var(--text)',
  }),
}
