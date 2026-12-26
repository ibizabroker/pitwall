import { html } from '../vendor/preact.js';
import { clock, dur, find, leftovers, many } from '../sim.js';
import { dayOf, minuteOfWeek } from '../format.js';
import { store } from '../store.js';
import { Headline } from './parts.js';

const KINDS = { needs: 'Needs you', limits: 'Limits', machine: 'Machine', sessions: 'Sessions' };
const PARTS = ['morning', 'afternoon', 'evening'];

function partOf(m) {
  const hour = (minuteOfWeek(m) % 1440) / 60;
  return hour < 12 ? 0 : hour < 17 ? 1 : 2;
}

function nextStep(d, e) {
  if (e.kind === 'limits') return ['Open limits', () => store.go('limits')];
  if (e.kind === 'machine') return ['See this Mac', () => store.go('machine')];
  const s = e.sid && find(d, e.sid);
  if (s && s.state === 'waiting' && e.kind === 'needs') return ['Go to it', () => store.openDialog({ kind: 'answer', id: s.id })];
  if (s) return ['Open session', () => store.openDialog({ kind: 'session', id: s.id })];
  if (e.left && leftovers(d).length) return ['Clean up', store.askLeft];
  return null;
}

function Event({ d, e }) {
  const next = nextStep(d, e);
  const needs = e.kind === 'needs';
  const age = d.now - e.t < 1 ? 'just now' : `${dur(d.now - e.t)} ago`;
  return html`
    <div class="event">
      <span class="wide">${e.fresh && html`<b class="new ${needs ? 'flag' : 'sky'}"><span class="dot"></span>New</b>`}</span>
      <span class="mute nowrap">${clock(e.t)}</span>
      <span><b>${e.who}</b> ${e.text}</span>
      <span class="mute right wide">${e.fresh && age}</span>
      <span class="wide ${needs ? 'flag' : 'mute'}">${KINDS[e.kind]}</span>
      ${next && html`<button class="link" type="button" onClick=${next[1]}>${next[0]}</button>`}
    </div>`;
}

function grouped(d, events) {
  const old = events.filter((e) => !e.fresh);
  const today = old.filter((e) => dayOf(e.t) === dayOf(d.now));
  return [
    ['Since you last looked', events.filter((e) => e.fresh)],
    ...[2, 1, 0].map((part) => [`${part === partOf(d.now) ? 'Earlier this' : 'This'} ${PARTS[part]}`, today.filter((e) => partOf(e.t) === part)]),
    ['Yesterday', old.filter((e) => dayOf(e.t) === dayOf(d.now) - 1)],
    ['Before yesterday', old.filter((e) => dayOf(e.t) < dayOf(d.now) - 1)],
  ].filter(([, list]) => list.length);
}

export function Activity({ d }) {
  const news = d.events.filter((e) => e.fresh);
  const need = news.filter((e) => e.kind === 'needs').length;
  const ofKind = (id) => d.events.filter((e) => id === 'all' || e.kind === id);
  const shown = ofKind(d.actFilter);
  return html`
    <${Headline} text=${news.length ? `${many(news.length, 'new thing')} since you last looked` : 'Nothing new since you last looked'}
      first=${`You last looked at ${clock(d.looked)}.`}
      then=${need ? `${need} of them ${need === 1 ? 'is an agent' : 'are agents'} waiting for you.` : ''} />
    <div class="filters">
      ${Object.entries({ all: 'All', ...KINDS }).filter(([id]) => id === d.actFilter || ofKind(id).length).map(([id, name]) => html`
        <button class="tab chip" type="button" aria-pressed=${String(d.actFilter === id)} onClick=${() => store.act((next) => { next.actFilter = id; })}>${name} ${ofKind(id).length}</button>`)}
    </div>
    <section class="card log">
      <div class="scroll-list">
        ${grouped(d, shown).map(([title, list]) => html`<div key=${title}><h4>${title}</h4>${list.map((e) => html`<${Event} key=${e.id} d=${d} e=${e} />`)}</div>`)}
        ${!shown.length && html`<p>Nothing of this kind in the last 7 days.</p>`}
      </div>
    </section>`;
}
