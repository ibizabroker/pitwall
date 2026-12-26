import { html } from '../vendor/preact.js';
import { clamp } from '../sim.js';

export const Headline = ({ text, tone = 'ink', first, then }) => html`
  <div class="headline">
    <h3 class="big ${tone}" tabindex="-1">${text}</h3>
    <p><span>${first}</span><span class="mute">${then}</span></p>
  </div>`;

export const Meter = ({ value, flag }) => html`
  <span class="meter ${flag ? 'is-flag' : ''}" aria-hidden="true"><span style=${{ width: value }}></span></span>`;

export const Reading = ({ value }) => html`
  <span class="reading"><${Meter} value=${value} /><span class="right">${value}</span></span>`;

export const Pair = ({ name, value, tone = 'ink' }) => html`
  <div class="pair"><b>${name}</b><b class=${tone}>${value}</b></div>`;

export const heightOf = (value, low, high) => 100 - clamp((value - low) / (high - low) * 100, 1, 99);
export const points = (list) => list.map(([x, y]) => `${x.toFixed(2)},${y.toFixed(2)}`).join(' ');
export const series = (list, low, high) => list.map((v, i) => [i * 100 / (list.length - 1), heightOf(v, low, high)]);

export const Line = ({ at, width = 2, dash }) => html`
  <polyline points=${at} fill="none" stroke="currentColor" stroke-width=${width} stroke-dasharray=${dash} vector-effect="non-scaling-stroke" />`;

export const Scale = () => html`<div class="scale" aria-hidden="true"><span>100%</span><span>50%</span><span>0%</span></div>`;
export const Grid = () => html`
  <path d="M0 0H100M0 50H100M0 100H100" stroke="var(--line)" fill="none" vector-effect="non-scaling-stroke" />`;
