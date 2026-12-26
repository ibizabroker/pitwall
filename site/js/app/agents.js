import { html } from '../vendor/preact.js';
import { alive, clock, cpuShare, dur, leftovers, many, mem, money, owned, pct, sum, waiting } from '../sim.js';
import { store } from '../store.js';
import { doing, isResting } from './describe.js';
import { Headline, Meter } from './parts.js';

const details = (s) => () => store.openDialog({ kind: 'session', id: s.id });
const cpuOf = (procs) => sum(procs, (p) => p.cpu);
const memOf = (procs) => mem(sum(procs, (p) => p.mem));

function headline(d, wait, run) {
  if (!wait.length && !run.length) return { text: 'No agents are running', first: 'Start one and it shows up here by itself.', then: 'There is nothing to set up or connect.' };
  const then = `Cost today is about ${money(sum(alive(d), (s) => s.cost))}, an estimate.`;
  const quiet = run.filter((s) => isResting(d, s)).length;
  const working = run.length - quiet;
  const others = `${run.length}${wait.length ? ' more' : ''} ${run.length === 1 ? 'is' : 'are'}`;
  const states = [[working, 'working'], [quiet, 'quiet']].filter(([n]) => n).map(([n, name]) => `${n} ${name}`).join(', ');
  const first = !run.length ? 'No others are running.' : quiet ? `${others} running: ${states}.` : `${others} working now.`;
  if (!wait.length) return { text: 'No agent needs you', first, then };
  return { text: wait.length === 1 ? '1 agent needs you' : `${wait.length} agents need you`, tone: 'flag', first, then };
}

function Waiting({ d, s }) {
  const procs = owned(d, s.id);
  return html`
    <section class="card is-flag">
      <div>
        <div class="pair wrap"><h4>${s.project} <span class="mute" style="font-weight: 400">${s.branch}</span></h4><span class="mute">${s.agent} in ${s.term}</span></div>
        <div class="pair wrap"><b class="flag">${doing(d, s).text}</b><span>${dur(d.now - s.since)}, since ${clock(s.since)}</span></div>
        <div class="facts mute"><span>${cpuShare(cpuOf(procs))} processor</span><span>${memOf(procs)}</span><span>${money(s.cost)} today</span></div>
      </div>
      <div class="btns">
        <button class="btn gold" type="button" onClick=${() => store.openDialog({ kind: 'answer', id: s.id })}>Go to it</button>
        <button class="btn" type="button" onClick=${details(s)}>Details</button>
      </div>
    </section>`;
}

function Running({ d, s }) {
  const procs = owned(d, s.id);
  const cpu = cpuOf(procs);
  const port = procs.find((p) => p.port)?.port;
  const now = doing(d, s);
  return html`
    <button class="agent row" type="button" onClick=${details(s)}>
      <span class="name"><span class="dot ${now.tone}"></span><b>${s.project}</b></span>
      <span class="mute wide">${s.branch}</span>
      <span class="mid">${s.agent}</span>
      <span class=${now.tone}>${now.text}</span>
      <span class="mute wide">${s.term}</span>
      <span class="reading wide"><${Meter} value=${pct(Math.min(100, cpu))} /><span class="right">${cpuShare(cpu)}</span></span>
      <span class="right wide">${memOf(procs)}</span>
      <span class="right wide">${s.cost ? money(s.cost) : ''}</span>
      <span class="right sky">${port ? `:${port}` : ''}</span>
    </button>`;
}

function Leftovers({ d }) {
  const left = leftovers(d);
  if (!left.length) return null;
  const what = left.every((p) => p.kind === 'dev') ? 'dev server' : 'program';
  const by = new Set(left.map((p) => p.leftBy));
  return html`
    <section class="card leftover">
      <div><h4>Leftovers</h4><p class="mute">${by.size === 1 ? `A finished ${left[0].leftBy} session` : `${by.size} finished sessions`} left ${many(left.length, what)} on, using ${memOf(left)}.</p></div>
      <div class="left-list" tabindex=${left.length > 4 ? 0 : undefined}>
        ${left.map((p) => html`<div class="left-item"><span><b>${p.name}</b> <span class="mute">${p.detail}</span></span><span class="mute">On for ${dur(d.now - p.since)}</span><span class="sky">${p.port ? `:${p.port}` : ''}</span><span class="right">${mem(p.mem)}</span></div>`)}
      </div>
      <button class="btn" type="button" onClick=${store.askLeft}>Clean up</button>
    </section>`;
}

export function Agents({ d }) {
  const wait = waiting(d);
  const run = alive(d).filter((s) => s.state !== 'waiting');
  return html`
    <${Headline} ...${headline(d, wait, run)} />
    <div class="agents scroll-list">
      ${wait.length > 0 && html`<div class="waiting scroll-list">${wait.map((s) => html`<${Waiting} key=${s.id} d=${d} s=${s} />`)}</div>`}
      ${run.length > 0 && html`<section class="card table">
        <div class="agent mute">
          <h4 class="ink">Running</h4><span class="wide">Branch</span><span class="mid">Agent</span><span>Doing</span><span class="wide">Terminal</span><span class="wide">Processor</span><span class="right wide">Memory</span><span class="right wide">Cost today</span><span class="right">Port</span>
        </div>
        <div class="scroll-list">${run.map((s) => html`<${Running} key=${s.id} d=${d} s=${s} />`)}</div>
      </section>`}
      <${Leftovers} d=${d} />
    </div>`;
}
