import { css } from '../styled-system/css/index.mjs'
export default {
  icon: css({ width: '16px', height: '16px', flexShrink: 0 }),
  form: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '9px',
    padding: '15px 20px',
    borderRadius: '16px',
    background: 'var(--raised)',
    fontSize: '13.5px',
  }),
  field: css({ display: 'flex', flexDirection: 'column', gap: '5px' }),
  help: css({ fontSize: '12px', color: 'var(--text-tertiary)' }),
  input: css({
    width: '100%',
    padding: '6px 8px',
    borderRadius: '8px',
    background: 'var(--inset)',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  controls: css({ display: 'flex', justifyContent: 'flex-end', alignItems: 'center', gap: '7px' }),
}
