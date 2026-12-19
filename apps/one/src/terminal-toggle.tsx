export function TerminalToggle({ open, toggle }: { open: boolean; toggle: () => void }) {
  return (
    <button type="button" aria-label="Terminal" aria-expanded={open} onClick={toggle}>
      <svg
        width="14"
        height="14"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="m8 9 3 3-3 3m5 0h3" />
        <path d="M3 6a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      </svg>
    </button>
  )
}
