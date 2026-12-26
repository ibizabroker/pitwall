import { html, useEffect, useRef } from '../vendor/preact.js';
import { COMMANDS } from '../data.js';
import { cpuShare, demand, find, many, mem, money, owned, SPILL_GB, sum } from '../sim.js';
import { store } from '../store.js';
import { doing } from './describe.js';

function Stop({ d, m }) {
  const items = d.procs.filter((p) => m.ids.includes(p.id));
  const ticked = items.filter((p) => !m.off.includes(p.id));
  const mb = sum(ticked, (p) => p.mem);
  const used = Math.min(demand(d), SPILL_GB);
  const [only] = ticked.length === 1 ? ticked : [];
  const flip = (id) => () => store.openDialog({ ...m, off: m.off.includes(id) ? m.off.filter((x) => x !== id) : [...m.off, id] });
  return html`
    <div class="stop-list">
      ${items.map((p) => html`
        <label class="stop-item" key=${p.id}>
          <input type="checkbox" checked=${!m.off.includes(p.id)} onChange=${flip(p.id)} />
          <span class="name"><b>${p.name}</b> <span class="mute">${p.detail}</span></span>
          <span class="size">${mem(p.mem)}</span>
        </label>`)}
    </div>
    <div class="pair wrap frees"><b class="mint">${ticked.length ? `Frees about ${mem(mb)} of memory` : 'Nothing is ticked'}</b><span class="mute">${used.toFixed(1)} GB used now, about ${Math.min(demand(d) - mb / 1024, SPILL_GB).toFixed(1)} GB after</span></div>
    <p class="mute">${only ? "pitwall asks it to close, and force closes it if it's still open after 3 seconds." : 'pitwall asks each one to close, and force closes any still open after 3 seconds.'}</p>
    <div class="btns">
      <button class="btn stop" type="button" disabled=${!ticked.length} onClick=${() => store.stopProcs(ticked.map((p) => p.id))}>${ticked.length ? `Stop ${only ? only.name : many(ticked.length, 'process', 'processes')}` : 'Nothing is ticked'}</button>
      <button class="btn" type="button" onClick=${store.closeDialog}>${only || items.length === 1 ? 'Keep it' : 'Keep them'}</button>
    </div>`;
}

const WAITS = { permission: 'is asking for permission', done: 'finished its turn' };

function questionOf(s) {
  if (s.why === 'permission') return { say: `${s.agent} wants to run this command:`, cmd: COMMANDS[(s.ask || 0) % COMMANDS.length], yes: 'Allow it', no: 'Do not allow it' };
  return { say: 'The work is finished and the tests pass. What is next?', yes: 'Write the docs too', no: 'That is all for now' };
}

function Answer({ s }) {
  const q = questionOf(s);
  return html`
    <div class="question"><div class="mute">${s.agent}, on the ${s.branch} branch</div><p>${q.say}</p>${q.cmd && html`<p class="mint">${q.cmd}</p>`}</div>
    <div class="btns">
      <button class="btn gold" type="button" onClick=${() => store.answer(s.id, 'work')}>${q.yes}</button>
      <button class="btn" type="button" onClick=${() => store.answer(s.id, s.why === 'done' ? 'rest' : 'work')}>${q.no}</button>
    </div>`;
}

function Session({ d, s }) {
  const procs = owned(d, s.id).sort((a, b) => b.mem - a.mem);
  const now = doing(d, s);
  const stat = (name, value, tone = 'ink') => html`<div><div class="mute">${name}</div><b class=${tone}>${value}</b></div>`;
  const others = procs.length - 1;
  const also = others === 0 ? '' : others === 1 ? ' and the program it started' : ` and the ${others} programs it started`;
  return html`
    <div class="stats">
      ${stat('Now', now.text, now.tone)}${stat('Processor', cpuShare(sum(procs, (p) => p.cpu)))}${stat('Memory', mem(sum(procs, (p) => p.mem)))}${stat('Cost today', s.cost ? money(s.cost) : 'None yet')}
    </div>
    <h3 class="rule">What is running in it</h3>
    ${procs.map((p) => html`
      <div class="started" key=${p.id}>
        <span><b>${p.name}${p.ai && ' itself'}</b> <span class="mute">${p.detail}</span> <span class="sky">${p.port ? `:${p.port}` : ''}</span></span><span class="right">${cpuShare(p.cpu)}</span><span class="right">${mem(p.mem)}</span>
        ${!p.ai && p.name !== 'Helper shells' && html`<button class="btn" type="button" aria-label=${`Stop ${p.name} ${p.detail}`} onClick=${() => store.askProc(p.id)}>Stop</button>`}
      </div>`)}
    <div class="btns">
      ${s.state === 'waiting' && html`<button class="btn gold" type="button" onClick=${() => store.openDialog({ kind: 'answer', id: s.id })}>Go to it</button>`}
      <button class="btn" type="button" onClick=${() => store.askSession(s.id)}>Stop session</button>
    </div>
    <p class="mute note">Stops ${s.agent}${also}. Your files stay.</p>`;
}

const LOOKS = { green: 'Racing green', paper: 'Paper' };
const SPEEDS = [[0.5, '½ second'], [1, '1 second'], [2, '2 seconds'], [5, '5 seconds']];

function Settings({ d }) {
  const choice = (key, value, text) => html`
    <button class="btn is-choice" type="button" aria-pressed=${String(d[key] === value)} onClick=${() => store.act((next) => { next[key] = value; })}>${text}</button>`;
  return html`
    <h3>Look</h3>
    <div class="choices">${Object.entries(LOOKS).map(([id, text]) => choice('theme', id, text))}</div>
    <h3>How often to refresh</h3>
    <p class="mute">Slower uses less battery.</p>
    <div class="choices" style="margin-bottom: 0">${SPEEDS.map(([seconds, text]) => choice('refresh', seconds, text))}</div>`;
}

const KEYS = [['↑ ↓', 'Move to the next thing'], ['Enter', 'Open or press it'], ['/', 'Search programs and projects'], ['Esc', 'Go back']];
const Help = () => KEYS.map(([key, does]) => html`<div class="key"><b>${key}</b><span>${does}</span></div>`);

function describe(d, m) {
  if (!m) return null;
  if (m.kind === 'settings') return { title: 'Click a choice and it is saved', lead: 'The outline marks what you have now.', body: html`<${Settings} d=${d} />` };
  if (m.kind === 'help') return { title: 'You can click everything', lead: 'The keyboard works too, once you have clicked inside the app.', body: html`<${Help} />` };
  if (m.kind === 'stop') return { title: m.title, lead: m.why, body: html`<${Stop} d=${d} m=${m} />` };
  const s = find(d, m.id);
  if (m.kind === 'session' && s) return { title: s.project, lead: `${s.agent} in ${s.term}, on the ${s.branch} branch.`, body: html`<${Session} d=${d} s=${s} />` };
  if (m.kind === 'answer' && s?.state === 'waiting') {
    return { title: `${s.project} ${WAITS[s.why]}`, lead: `The real app ${s.term === 'VS Code' ? 'brings VS Code to the front' : `takes you to its pane in ${s.term}`}. Here you can answer right away.`, body: html`<${Answer} s=${s} />` };
  }
  return null;
}

function returnFocus(fromTrack) {
  if (document.activeElement !== document.body) return;
  const heading = document.querySelector(fromTrack ? '#track h1' : '#app h3');
  heading.tabIndex = -1;
  heading.focus({ preventScroll: true });
}

export function Dialogs() {
  const d = store.useStore();
  const box = useRef();
  const fromTrack = useRef(false);
  const content = describe(d, d.modal);
  const step = content && `${d.modal.kind} ${content.title}`;
  useEffect(() => {
    const el = box.current;
    if (step) {
      if (!el.open) {
        fromTrack.current = !document.activeElement?.closest('#app');
        el.showModal();
      }
      el.scrollTop = 0;
      el.querySelector('h2').focus();
    } else if (el.open) {
      el.close();
      returnFocus(fromTrack.current);
    }
  }, [step]);
  const onCancel = (e) => { e.preventDefault(); store.closeDialog(); };
  const onClick = (e) => { if (e.target === box.current) store.closeDialog(); };
  return html`
    <dialog ref=${box} class="theme dialog" data-theme=${d.theme} aria-labelledby="dialog-title" onCancel=${onCancel} onClick=${onClick}>
      ${content && html`
        <div class="pair"><h2 id="dialog-title" tabindex="-1">${content.title}</h2><button class="tab close" type="button" onClick=${store.closeDialog}>Close</button></div>
        <p class="dialog-lead">${content.lead}</p>
        ${content.body}`}
    </dialog>`;
}
