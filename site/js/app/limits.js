import { html } from '../vendor/preact.js';
import { alive, clamp, clock, dur, money, outlook, outlook5, pct, sum, WEEK } from '../sim.js';
import { dayName, dayOf, hourOf } from '../format.js';
import { store } from '../store.js';
import { Headline, Meter } from './parts.js';
import { WeekChart } from './week-chart.js';

const RENEWS = 'Sunday at 8 PM';
const UNTOUCHED = 'Hardly touched. Room to spare.';
const PARTS = [
  [0.9, 'a little less than'], [0.7, 'about three quarters as much as'], [0.58, 'about two thirds as much as'],
  [0.42, 'about half as much as'], [0.29, 'about a third as much as'], [0.225, 'about a quarter as much as'],
  [0.18, 'about one fifth as much as'], [0.145, 'about one sixth as much as'], [0.11, 'about one eighth as much as'],
  [0.09, 'about one tenth as much as'], [0, 'less than one tenth as much as'],
];
const partOf = (share) => PARTS.find(([least]) => share >= least)[1];

function runsOut(d, at) {
  const days = dayOf(at) - dayOf(d.now);
  return days === 0 ? `around ${hourOf(at)}` : days === 1 ? 'tomorrow' : `on ${dayName(at)}`;
}

function headline(d, o, o5) {
  if (d.used >= 100) return { text: "Claude's week is used up", tone: 'red', first: `It renews on ${RENEWS}.`, then: `That is in ${dur(o.end - d.now)}.` };
  if (d.used5 >= 100) return { text: "Claude's 5 hours are used up", tone: 'red', first: `It renews at ${clock(d.reset5)}.`, then: `That is in ${dur(d.reset5 - d.now)}.` };
  if (o5.runs && !(o.runs && o.at < o5.at)) {
    return {
      text: `Claude's 5 hours run out ${runsOut(d, o5.at)}`, tone: 'flag',
      first: 'If you keep going at this pace.', then: `It renews at ${clock(d.reset5)}, ${dur(d.reset5 - o5.at)} later.`,
    };
  }
  if (o.runs) {
    const today = dayOf(o.at) === dayOf(d.now);
    return {
      text: `Claude's week runs out ${runsOut(d, o.at)}`, tone: 'flag',
      first: today ? 'If you keep going at this pace.' : `Around ${hourOf(o.at)}, if you keep going at this pace.`,
      then: `It renews on ${RENEWS}, ${dur(o.end - o.at)} later.`,
    };
  }
  if (!o.rate) return { text: 'No limit is about to run out', tone: 'ink', first: 'As far as the readings so far can tell.' };
  return { text: 'Every limit lasts until it renews', tone: 'ink', first: 'At the pace of the last half hour.' };
}

function advice(d, o) {
  if (!o.runs) return 'You can keep using Claude as you do now.';
  const spare = (100 - d.used) / o.hoursLeft, soFar = d.used / ((d.now - d.weekStart) / 60);
  if (spare < soFar * 0.95) return `To make it last, use Claude ${partOf(spare / soFar)} you have so far.`;
  return `To make it last, use Claude ${partOf(spare / o.rate)} in the last half hour.`;
}

function Advice({ d, o }) {
  const gone = d.now - d.weekStart;
  if (gone < WEEK / 20 || d.used < 1 || !o.rate) return null;
  const perHour = (100 - d.used) / o.hoursLeft, days = o.hoursLeft >= 48;
  const spent = gone < 2880 ? `${Math.floor(gone / 60)} hours` : dur(gone);
  return html`<div class="rule" style="margin-top: 12px"><b>${advice(d, o)}</b><p class="mute">You used ${pct(d.used)} in the first ${spent}. What is left comes to about ${pct(perHour * (days ? 24 : 1))} ${days ? 'a day' : 'an hour'}.</p></div>`;
}

function Week({ d, o }) {
  const border = d.used >= 100 ? 'is-red' : o.runs ? 'is-flag' : '';
  return html`
    <section class="card ${border}">
      <div class="pair wrap"><h4>Claude week <span class="flag">${pct(d.used)} used</span></h4><span class="mute legend">Solid: so far. Dashed: at this pace.</span><span class="mute">Renews Sunday, 8 PM</span></div>
      <${WeekChart} d=${d} o=${o} />
      <${Advice} d=${d} o=${o} />
    </section>`;
}

function Today({ d }) {
  const costs = alive(d).filter((s) => s.agent === 'Claude' && s.cost > 0).sort((a, b) => b.cost - a.cost);
  const total = sum(costs, (s) => s.cost);
  const [lead] = costs;
  if (!lead) return null;
  const open = (s) => () => store.openDialog({ kind: 'session', id: s.id });
  return html`
    <section class="card table last">
      <div class="pair wrap" style="padding: 0 8px 8px">
        <h4>Where Claude went today</h4>
        ${lead.cost / total > 0.5 && html`<span class="mute">${lead.project} is over half of it.</span>`}
        <span class="mute">${money(total)}, an estimate</span>
      </div>
      ${costs.map((s) => html`
        <button class="cost row" type="button" key=${s.id} onClick=${open(s)}><span><b>${s.project}</b> <span class="mute">${s.branch}</span></span><${Meter} value=${`${s.cost / lead.cost * 100}%`} /><span class="right">${money(s.cost)}</span></button>`)}
      <p class="mute" style="padding: 8px 8px 0">Only agents that are open now are counted.</p>
    </section>`;
}

function FiveHours({ d, o5 }) {
  const back = `at ${clock(d.reset5)}, in ${dur(d.reset5 - d.now)}`;
  const [tone, text] = d.used5 >= 100 ? ['red', `Used up. The full limit is back ${back}.`]
    : o5.runs ? ['flag', `Runs out around ${clock(o5.at)}, before it renews.`]
    : d.used5 < 5 ? ['mint', UNTOUCHED]
    : ['mint', `Fine. It lasts until it renews ${back}.`];
  const evenPace = clamp((300 - (d.reset5 - d.now)) / 3, 0, 100);
  return html`
    <section class="card">
      <div class="pair"><h4>Claude 5 hours</h4><b>${pct(d.used5)}</b></div>
      <div class="limit-meter"><${Meter} value=${pct(d.used5)} flag=${o5.runs || d.used5 >= 100} /><span class="tick" style=${{ left: `${evenPace}%` }}></span></div>
      <p class=${tone}>${text}</p>
      <p class="mute">The tick marks an even pace.</p>
    </section>`;
}

export function Limits({ d }) {
  const o = outlook(d);
  const o5 = outlook5(d);
  return html`
    <${Headline} ...${headline(d, o, o5)} />
    <div class="with-side">
      <div class="column"><${Week} d=${d} o=${o} /><${Today} d=${d} /></div>
      <div class="column">
        <${FiveHours} d=${d} o5=${o5} />
        <section class="card">
          <div class="pair"><h4>Codex month</h4><b>${pct(d.codex)}</b></div>
          <div class="limit-meter"><${Meter} value=${pct(d.codex)} /></div>
          <p class="mint">${d.codex < 5 ? UNTOUCHED : 'Fine at this pace.'}</p>
        </section>
        <section class="card last">
          <h4>How fresh is this?</h4>
          <p>Read under a minute ago.</p>
          <p class="mute">Next check in under a minute.</p>
          <p class="mute">A check runs Claude's and Codex's own command on this Mac.</p>
        </section>
      </div>
    </div>`;
}
