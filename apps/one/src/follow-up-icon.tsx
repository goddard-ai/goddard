// Matches the desktop queue controls in assets/icons.
export function FollowUpIcon({
  name,
  size = 12,
}: {
  name: 'bot' | 'queue' | 'play' | 'trash' | 'ellipsis' | 'corner-down-right' | 'pencil'
  size?: number
}) {
  switch (name) {
    case 'bot':
      return (
        <svg
          aria-hidden="true"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="#000"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M12 8V4H8" />
          <rect x="4" y="8" rx="2" />
          <path d="M2 14h2" />
          <path d="M20 14h2" />
          <path d="M15 13v2" />
          <path d="M9 13v2" />
        </svg>
      )
    case 'queue':
      return (
        <svg
          aria-hidden="true"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="#000"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M4 4h16" />
          <path d="M4 4v7a4 4 0 0 0 4 4h12" />
          <polyline points="15 10 20 15 15 20" />
        </svg>
      )
    case 'play':
      return (
        <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24">
          <path
            d="M7 4.5v15c0 .9 1 1.5 1.8 1l11.9-7.5c.8-.5.8-1.6 0-2.1L8.8 3.4C8 3 7 3.6 7 4.5Z"
            fill="#000"
          />
        </svg>
      )
    case 'trash':
      return (
        <svg
          aria-hidden="true"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="#000"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M10 11v6" />
          <path d="M14 11v6" />
          <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6" />
          <path d="M3 6h18" />
          <path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
        </svg>
      )
    case 'ellipsis':
      return (
        <svg
          aria-hidden="true"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="#000"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <circle cx="12" cy="12" r="1" />
          <circle cx="19" cy="12" r="1" />
          <circle cx="5" cy="12" r="1" />
        </svg>
      )
    case 'corner-down-right':
      return (
        <svg
          aria-hidden="true"
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="#000"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <polyline points="15 10 20 15 15 20" />
          <path d="M4 4v7a4 4 0 0 0 4 4h12" />
        </svg>
      )
    case 'pencil':
      return (
        <svg aria-hidden="true" width={size} height={size} viewBox="0 0 14 14">
          <g
            id="pencil"
            stroke="none"
            fill="none"
            fillRule="evenodd"
            strokeLinecap="round"
            strokeWidth="1"
          >
            <g id="Group" transform="translate(1.7999, 1.7996)" stroke="#666666">
              <path
                d="M9.97067244,2.50249341 C10.5431945,1.93011496 10.5433109,1.00198974 9.97093243,0.4294677 C9.39855399,-0.14305434 8.47042877,-0.143170755 7.89790672,0.429207679 L0.957833635,7.3708408 C0.837097052,7.49122357 0.747808099,7.63944323 0.6978279,7.80245032 L0.010892747,10.0655402 C-0.0164882603,10.1571638 0.00863515559,10.2564227 0.0763082152,10.3239872 C0.143981275,10.3915516 0.243280439,10.4165155 0.334859893,10.3889874 L2.59846982,9.70257223 C2.76132138,9.65304179 2.90952676,9.56429712 3.03007935,9.44412653 L9.97067244,2.50249341 Z"
                id="Path"
                strokeWidth="1.2"
              ></path>
              <line
                x1="6.76012162"
                y1="1.56023263"
                x2="8.84016751"
                y2="3.64027851"
                id="Path"
                strokeWidth="1.2"
              ></line>
            </g>
          </g>
        </svg>
      )
  }
}
