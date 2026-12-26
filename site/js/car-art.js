import { html } from './vendor/preact.js';

const BODY = 'M-36 -11H-29V-4H-22C-18 -10 -10 -11 0 -10C6 -9 9 -5 14 -4L29 -3V-13H36V13H29V3L14 4C9 5 6 9 0 10C-10 11 -18 10 -22 4H-29V11H-36Z';
const VIEW = '-38 -17 76 34';

const MARKS = {
  Claude: html`<path d="M-29 0H-12M8 0H29" stroke="var(--page)" stroke-width="3" />`,
  Codex: html`<path d="M-17 -9V9M-13 -10V10" stroke="var(--page)" stroke-width="2" />`,
  OpenCode: html`<circle cx="-15" cy="0" r="4" fill="var(--page)" />`,
};
const PAINT = { Claude: 'var(--ink)', Codex: 'var(--sky)', OpenCode: 'var(--mint)' };

export const CarArt = ({ agent }) => html`
  <svg class="car-art" viewBox=${VIEW} aria-hidden="true">
    <g fill="var(--tyre)">
      <rect x="-28" y="-17" width="15" height="8" rx="2.5" /><rect x="-28" y="9" width="15" height="8" rx="2.5" />
      <rect x="13" y="-16" width="12" height="7" rx="2.5" /><rect x="13" y="9" width="12" height="7" rx="2.5" />
      <path d="M-20 -12V12M19 -12V12" stroke="var(--tyre)" stroke-width="2.5" />
    </g>
    <path d=${BODY} fill=${PAINT[agent]} />
    ${MARKS[agent]}
    <ellipse rx="8" ry="5" fill="var(--page)" /><circle cx="-1" r="3.6" fill="var(--ink)" />
  </svg>`;

export const LeftoverArt = () => html`
  <svg class="car-art" viewBox=${VIEW} aria-hidden="true">
    <g fill="var(--tyre)">
      <rect x="-28" y="-17" width="15" height="8" rx="2.5" /><rect x="-26" y="10" width="15" height="8" rx="2.5" transform="rotate(16 -18 14)" />
      <rect x="13" y="-16" width="12" height="7" rx="2.5" /><rect x="13" y="9" width="12" height="7" rx="2.5" transform="rotate(-20 19 12)" />
    </g>
    <path d=${BODY} fill="var(--wreck)" />
    <ellipse rx="8" ry="5" fill="var(--page)" />
    <path d="M-18 -4L-8 4M-8 -4L-18 4" stroke="var(--page)" stroke-width="2.5" stroke-linecap="round" />
  </svg>`;

export const TruckArt = () => html`
  <svg class="car-art" viewBox=${VIEW} aria-hidden="true">
    <rect x="-34" y="-15" width="46" height="30" rx="4" fill="var(--page)" /><rect x="-31" y="-12" width="40" height="24" rx="2" fill="var(--yellow)" />
    <path d="M-36 0H-4" stroke="var(--page)" stroke-width="5" stroke-linecap="round" />
    <rect x="14" y="-14" width="21" height="28" rx="6" fill="var(--ink)" /><rect x="23" y="-10" width="7" height="20" rx="3" fill="var(--page)" />
  </svg>`;
