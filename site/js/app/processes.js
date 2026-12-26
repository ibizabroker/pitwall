import { html } from '../vendor/preact.js';
import { cpuShare, find, leftovers, mem, topProc } from '../sim.js';
import { store } from '../store.js';
import { about, belongsTo, startedBy } from './describe.js';
import { Headline, Meter } from './parts.js';

const set = (change) => () => store.act((d) => { Object.assign(d, change); });

const FILTERS = {
  all: { name: 'All', test: () => true },
  agents: { name: 'From agents', test: (p) => p.owner || p.leftBy },
  left: { name: 'Leftovers', test: (p) => p.leftBy },
  port: { name: 'Using a port', test: (p) => p.port },
};
const ORDER = {
  name: (a, b) => a.name.localeCompare(b.name),
  cpu: (a, b) => b.cpu - a.cpu,
  mem: (a, b) => b.mem - a.mem,
};

function matching(d) {
  const words = d.q.trim().toLowerCase();
  const text = (p) => `${p.name} ${p.detail} ${belongsTo(d, p)} ${p.port || ''}`.toLowerCase();
  return d.procs.filter(FILTERS[d.filter].test).filter((p) => text(p).includes(words)).sort(ORDER[d.sort]);
}

const Sort = ({ d, id, name }) => html`
  <button class="tab chip" type="button" aria-pressed=${String(d.sort === id)} onClick=${set({ sort: id })}>
    ${name}${d.sort === id && html`<svg width="9" height="6" viewBox="0 0 9 6" aria-hidden="true"><path d="M0 0H9L4.5 6Z" fill="currentColor" /></svg>`}
  </button>`;

function Row({ d, p, most }) {
  const tone = p.leftBy ? 'flag' : p.owner ? 'ink' : 'mute';
  return html`
    <button class="proc row" type="button" aria-pressed=${String(p.id === d.sel)} onClick=${set({ sel: p.id })}>
      <span><b>${p.name}</b> <span class="mute">${p.detail}</span></span>
      <span class="wide ${tone}">${belongsTo(d, p)}</span>
      <span class="reading"><${Meter} value=${`${p.cpu / most * 100}%`} /><span class="right">${cpuShare(p.cpu)}</span></span>
      <span class="right nowrap">${mem(p.mem)}</span>
      <span class="right wide sky">${p.port ? `:${p.port}` : ''}</span>
    </button>`;
}

function Picked({ d, p }) {
  const { what, note } = about(d, p);
  const session = p.owner && find(d, p.owner);
  const canStop = !p.mac && !p.keep;
  const [program, ...args] = (p.cmd || '').split(' ');
  const fact = (name, value) => html`<div class="pair"><span class="mute">${name}</span><b>${value}</b></div>`;
  return html`
    <section class="card is-picked side" aria-label="The program you picked">
      <h4>${p.name} <span class="mute" style="font-weight: 400">${p.detail}</span></h4>
      <p>${what}</p>
      ${!p.ai && html`<div class="rule"><div class="mute">Started by</div><div>${startedBy(d, p)}</div></div>`}
      ${p.port && html`<div><div class="mute">Web address</div><div>http://localhost:${p.port}</div><div class=${p.id === 'st-dev' ? 'flag' : 'mute'}>${p.id === 'st-dev' ? 'Other devices on your network can open it.' : 'Only this Mac can open it.'}</div></div>`}
      <div class="rule">${fact('Processor', cpuShare(p.cpu))}${fact('Memory', mem(p.mem))}${fact('Power', `${(p.cpu * 0.046 + p.gpu * 0.13).toFixed(1)} W`)}</div>
      ${p.cmd && html`<div class="rule"><div class="mute">Command</div><div class="command">${program}</div>${args.length > 0 && html`<div class="mute">The rest is hidden: it can hold passwords.</div>`}</div>`}
      <p class="mute">${note}</p>
      ${(session || canStop) && html`<div class="btns">
        ${session && html`<button class="btn" type="button" onClick=${() => store.openDialog({ kind: 'session', id: session.id })}>Go to session</button>`}
        ${canStop && html`<button class="btn stop" type="button" onClick=${() => store.askProc(p.id)}>Stop it</button>`}
      </div>`}
      ${canStop && html`<p class="mute">It asks you before stopping.</p>`}
    </section>`;
}

export function Processes({ d }) {
  const top = topProc(d);
  const list = matching(d);
  const cores = Math.round(top.cpu / 100);
  const most = Math.max(...d.procs.map((p) => p.cpu), 1);
  return html`
    <${Headline} text=${`${top.name} is using the most`} first=${`${cpuShare(top.cpu)} of the processor${cores < 2 ? '' : `, about ${cores} cores`}.`} then="100% would be the whole computer." />
    <div class="with-side">
      <div class="column">
        <div class="finder">
          <label class="search"><b class="flag" aria-hidden="true">/</b><input type="search" aria-label="Find an app or project" placeholder="Find an app or project" value=${d.q} onInput=${(e) => set({ q: e.target.value })()} /></label>
          ${Object.entries(FILTERS).map(([id, f]) => html`
            <button class="btn is-choice" type="button" aria-pressed=${String(d.filter === id)} onClick=${set({ filter: id })}>${f.name} ${d.procs.filter(f.test).length}</button>`)}
        </div>
        <section class="card table">
          <div class="proc proc-head"><${Sort} d=${d} id="name" name="Name" /><span class="wide">Belongs to</span><${Sort} d=${d} id="cpu" name="Processor" /><${Sort} d=${d} id="mem" name="Memory" /><span class="right wide">Port</span></div>
          <div class="proc-list scroll-list">
            ${list.map((p) => html`<${Row} key=${p.id} d=${d} p=${p} most=${most} />`)}
            ${!list.length && html`<p style="padding: 24px 9px 0">${d.filter === 'left' && !leftovers(d).length ? 'Nothing is left over. Anything left running shows up here.' : 'Nothing matches that.'}</p>
              <button class="link" style="padding: 8px 9px" type="button" onClick=${set({ q: '', filter: 'all' })}>Show everything</button>`}
          </div>
        </section>
      </div>
      <${Picked} d=${d} p=${d.procs.find((p) => p.id === d.sel)} />
    </div>`;
}
