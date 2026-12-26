import { html } from './vendor/preact.js';
import { alive, blocked, cpuShare, dur, find, many, mem, money, owned, sum, waiting } from './sim.js';
import { store } from './store.js';

const ASKING = {
  permission: ['Asking for permission', 'It stopped until you say yes or no.'],
  done: ['Finished its turn', 'It wants to know what to do next.'],
};

function doing(d, { state, why, since, agent }) {
  const time = dur(d.now - since);
  if (state === 'waiting') return { tone: 'needs', text: `${ASKING[why][0]}, ${time} ago`, more: ASKING[why][1] };
  if (state === 'quiet') return { tone: 'quiet', text: `Quiet for ${time}`, more: 'Nothing to do, so it just rolls along.' };
  if (agent === 'Claude' && blocked(d)) return { tone: 'quiet', text: `Quiet for ${time}`, more: 'Its limit is used up, so it rolls along until that renews.' };
  return { tone: 'busy', text: `Working for ${time}`, more: 'Nothing to answer right now.' };
}

export const carStatus = (d, session) => doing(d, session).text;
export const selectCar = (id) => store.act((d) => { d.carSel = id; });

export const shownCar = (d) => d.carSel ? find(d, d.carSel) : waiting(d)[0];

export function CarPanel({ d }) {
  const session = shownCar(d);
  return session ? html`<${OneCar} d=${d} session=${session} />` : html`<${AllCars} d=${d} />`;
}

function OneCar({ d, session }) {
  const programs = owned(d, session.id), now = doing(d, session), asks = session.state === 'waiting';
  return html`
    <div class="panel ${asks ? 'panel-needs' : ''}">
      <div class="panel-about">
        <div class="panel-title">
          <h2>${session.project}</h2>
          <button type="button" class="panel-link" onClick=${() => selectCar('all')}>All agents</button>
        </div>
        <p class="quiet">${session.agent} in ${session.term}, on ${session.branch}</p>
        <p class="panel-status"><strong class="tone-${now.tone}">${now.text}</strong><br />${now.more}</p>
        <p class="panel-numbers quiet">
          <span><strong>${cpuShare(sum(programs, (p) => p.cpu))}</strong> processor</span>
          <span><strong>${mem(sum(programs, (p) => p.mem))}</strong> memory</span>
          <span><strong>${money(session.cost)}</strong> today</span>
        </p>
      </div>
      <div class="panel-actions">
        ${asks && html`<button type="button" class="track-button yellow" onClick=${() => store.openDialog({ kind: 'answer', id: session.id })}>Answer it</button>`}
        ${session.state === 'working' && html`<button type="button" class="track-button soft" onClick=${() => store.letAgentAsk(session.id)}>Let it need you</button>`}
        <button type="button" class="track-button soft" onClick=${() => store.askSession(session.id)}>Stop it</button>
      </div>
    </div>`;
}

function AllCars({ d }) {
  const cars = alive(d), asking = waiting(d).length;
  return html`
    <div class="panel">
      <div class="panel-about">
        <h2 class=${asking ? 'tone-needs' : ''}>${asking ? `${many(asking, 'agent')} ${asking === 1 ? 'needs' : 'need'} you` : 'Nobody is waiting for you'}</h2>
        <p class="quiet">${cars.length ? 'Pick a car to see what it is doing.' : 'No agents are running. Send one out below.'}</p>
      </div>
      <div class="panel-list">
        ${cars.map((s) => html`
          <button type="button" key=${s.id} class="panel-row" onClick=${() => selectCar(s.id)}>
            <span class="dot tone-${doing(d, s).tone}"></span><span class="panel-name">${s.project}</span>
          </button>`)}
      </div>
    </div>`;
}
