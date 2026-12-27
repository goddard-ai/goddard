import { createContext, useContext } from 'react'

export const GitPanelEnabled = createContext(false)

export function GitPanelToggle({ open, toggle }: { open: boolean; toggle: () => void }) {
  if (!useContext(GitPanelEnabled)) return null
  return (
    <button type="button" aria-label="Git" aria-expanded={open} onClick={toggle}>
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
        <line x1="6" x2="6" y1="3" y2="15" />
        <circle cx="18" cy="6" r="3" />
        <circle cx="6" cy="18" r="3" />
        <path d="M18 9a9 9 0 0 1-9 9" />
      </svg>
    </button>
  )
}
