import { html } from './vendor/preact.js';

export function Circuit({ circuit: c, memory }) {
  const edge = c.width === 390 ? 5 : 6, [x, y] = c.start, top = y - c.roadWidth / 2, bottom = y + c.roadWidth / 2;
  return html`
    <svg class="circuit" viewBox="0 0 ${c.width} ${c.height}" aria-hidden="true">
      <g fill="none">
        <path d=${c.pit.line} stroke="var(--ink)" stroke-width=${c.pitWidth + edge} />
        <path d=${c.track.corners} stroke="var(--ink)" stroke-width=${c.roadWidth + c.kerb + edge} />
        <path d=${c.track.corners} stroke="var(--page)" stroke-width=${c.roadWidth + c.kerb + edge} stroke-dasharray="${c.kerb} ${c.kerb}" />
        <path d=${c.track.line} stroke="var(--ink)" stroke-width=${c.roadWidth + edge} />
        <path d=${c.pit.line} stroke="var(--raised)" stroke-width=${c.pitWidth} />
        <path d=${c.track.line} stroke="var(--hover)" stroke-width=${c.roadWidth} />
        <path d=${c.boxLines} stroke="var(--ink)" stroke-width="2" />
        <path d="M${x} ${top}V${bottom}" stroke="var(--ink)" stroke-width=${c.check} stroke-dasharray=${c.check} />
        <path d="M${x + c.check} ${top + c.check}V${bottom}" stroke="var(--ink)" stroke-width=${c.check} stroke-dasharray=${c.check} />
      </g>
      ${memory !== 'fine' && c.flags.map(([left, foot]) => html`
        <g transform="translate(${left} ${foot}) scale(${c.flagSize})">
          <path d="M0 34V-26" stroke="var(--page)" stroke-width="5" stroke-linecap="round" />
          <path d="M2 -26C16 -34 26 -18 44 -26V4C26 12 16 -4 2 4Z" fill=${memory === 'full' ? 'var(--coral)' : 'var(--yellow)'} stroke="var(--page)" stroke-width="3" stroke-linejoin="round" />
        </g>`)}
    </svg>`;
}
