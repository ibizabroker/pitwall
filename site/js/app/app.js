import { html, useEffect, useRef } from '../vendor/preact.js';
import { clamp, waiting } from '../sim.js';
import { store } from '../store.js';
import { Activity } from './activity.js';
import { Agents } from './agents.js';
import { Limits } from './limits.js';
import { Machine } from './machine.js';
import { Processes } from './processes.js';

const SCREENS = { machine: Machine, agents: Agents, processes: Processes, limits: Limits, activity: Activity };
const nameOf = (id) => id[0].toUpperCase() + id.slice(1);

function search() {
  store.go('processes', { filter: 'all' });
  requestAnimationFrame(() => document.querySelector('#app input[type=search]').focus());
}

function moveFocus(app, by) {
  const all = [...app.querySelectorAll('button, input')].filter((el) => el.offsetParent && !el.disabled);
  all[clamp(all.indexOf(document.activeElement) + by, 0, all.length - 1)].focus();
}

function onKeyDown(e) {
  const typing = e.target.type === 'search';
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.key === '/' && !typing) search();
  else if (e.key === 'ArrowDown') moveFocus(e.currentTarget, 1);
  else if (e.key === 'ArrowUp') moveFocus(e.currentTarget, -1);
  else if (e.key === 'Escape' && typing) store.act((d) => { d.q = ''; });
  else return;
  e.preventDefault();
}

export function App() {
  const d = store.useStore();
  const app = useRef();
  const shown = useRef(d.tab);
  const Screen = SCREENS[d.tab];
  const wait = waiting(d).length;

  useEffect(() => {
    if (shown.current === d.tab) return;
    shown.current = d.tab;
    const heading = app.current.querySelector('h3');
    if (heading.getBoundingClientRect().top < 0) app.current.scrollIntoView({ block: 'start' });
    if (document.activeElement === document.body) heading.focus({ preventScroll: true });
  }, [d.tab]);

  return html`
    <h2 class="app-title">The same agents in pitwall</h2>
    <section id="app" ref=${app} class="theme app" data-theme=${d.theme} aria-label="A demo of pitwall" onKeyDown=${onKeyDown}>
      <div class="bar">
        <span class="app-name">pitwall</span>
        <nav class="tabs" aria-label="Screens in the app">
          ${Object.keys(SCREENS).map((id) => html`
            <button class="tab" type="button" aria-current=${d.tab === id ? 'page' : undefined} onClick=${() => store.go(id)}>
              ${nameOf(id)}${id === 'agents' && wait > 0 && html`<span class="badge">${wait}</span>`}
            </button>`)}
        </nav>
        <div class="tools">
          <button class="tab" type="button" onClick=${search}>/ Search</button>
          <button class="tab" type="button" onClick=${() => store.openDialog({ kind: 'settings' })}>Settings</button>
          <button class="tab help" type="button" onClick=${() => store.openDialog({ kind: 'help' })}>? Help</button>
        </div>
      </div>
      <div class="screen" key=${d.tab}><${Screen} d=${d} /></div>
      <div class="keys"><span class="keys-help">Click anything. Or press ↑ ↓ to move, Enter to open, Esc to go back.</span><span>pitwall itself: 1% of this Mac's processor, 14 MB</span></div>
    </section>`;
}
