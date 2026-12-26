import { html } from '../vendor/preact.js';
import { clamp, pct, WEEK } from '../sim.js';
import { dayName, dayOf, hourOf } from '../format.js';
import { Grid, Line, points, Scale } from './parts.js';

const DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

export function WeekChart({ d, o }) {
  const across = (t) => clamp((t - d.weekStart) / WEEK * 100, 0, 100);
  const nowX = across(d.now);
  const outX = o.runs ? across(o.at) : 100;
  const endY = o.runs ? 0 : Math.max(0, 100 - d.used - o.rate * o.hoursLeft);
  const soFar = points(d.hist.map(([t, used]) => [across(t), 100 - used]));
  const area = `${across(d.hist[0][0])},100 ${soFar} ${nowX},100`;
  const ahead = points([[nowX, 100 - d.used], [outX, endY]]);
  const nowLeft = nowX > 74;
  const outLeft = outX > 52;
  const nowY = d.used < 20 ? '-32px' : o.runs && d.used > 75 ? '68px' : '12px';
  const daysLeft = dayOf(o.at) - dayOf(d.now);
  const out = o.runs && (daysLeft === 0 ? 'around' : daysLeft === 1 ? 'tomorrow,' : `${dayName(o.at).slice(0, 3)},`);
  const today = d.now - d.weekStart >= 240 ? dayName(d.now) : '';
  return html`
    <div class="chart" style="margin-top: 24px">
      <${Scale} />
      <div class="plot is-week">
        ${o.runs && html`<div class="no-claude" style=${{ width: `${100 - outX}%` }}></div>`}
        <svg viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="How much of Claude's week is used, and where this pace leads">
          <${Grid} />
          <path d="M0 100L100 0" stroke="var(--mute)" stroke-width="1.5" fill="none" vector-effect="non-scaling-stroke" />
          <polygon points=${area} fill="currentColor" opacity=".22" />
          <${Line} at=${ahead} dash="5 5" />
          <${Line} at=${soFar} width="3" />
        </svg>
        <span class="point" style=${{ left: `${nowX}%`, top: `${100 - d.used}%` }}></span>
        <span class="even">Even pace</span>
        <b class="now" style=${{ left: `${nowX}%`, top: `${100 - d.used}%`, transform: `translate(${nowLeft ? 'calc(-100% - 12px)' : '12px'}, ${nowY})` }}>Now, ${pct(d.used)}</b>
        ${o.runs && html`
          <span class="point red" style=${{ left: `${outX}%`, top: 0 }}></span>
          <span class="out ${outLeft ? 'right' : ''}" style=${{ left: `${outX}%`, transform: `translateX(${outLeft ? 'calc(-100% - 14px)' : '14px'})` }}><b class="red">Runs out ${out} ${hourOf(o.at)}</b><span class="mute">No Claude until it renews</span></span>`}
      </div>
      <span></span>
      <div class="days">${DAYS.map((name, i) => html`<span class=${name === today ? 'is-today' : ''} style=${{ left: `${(4 + 24 * i) / 168 * 100}%` }}>${name.slice(0, 3)}</span>`)}</div>
    </div>`;
}
