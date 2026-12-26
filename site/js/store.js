import { useEffect, useState } from './vendor/preact.js';
import { consequence } from './app/describe.js';
import * as actions from './actions.js';
import { find, fresh, leftovers, many, owned } from './sim.js';

const calm = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;

let d = fresh();
let paused = calm();
let timePasses = 0;
const listeners = new Set();
const notify = () => listeners.forEach((fn) => fn());

function act(change) {
  const next = structuredClone(d);
  const result = change(next);
  d = next;
  notify();
  return result;
}
const run = (action, ...args) => act((next) => actions.perform(next, action, ...args));

function passHours(hours) {
  if (d.busy) return;
  const usedBefore = d.used;
  let left = hours * 4;
  if (calm()) {
    act((next) => {
      while (left-- > 0) actions.quarterHour(next);
      actions.finishTime(next, usedBefore);
    });
    return;
  }
  act((next) => { next.busy = true; });
  timePasses = setInterval(() => {
    left--;
    if (!left) clearInterval(timePasses);
    act((next) => {
      actions.quarterHour(next);
      if (!left) actions.finishTime(next, usedBefore);
    });
  }, 160);
}

function reset() {
  clearInterval(timePasses);
  paused = calm();
  d = { ...fresh(), theme: d.theme, refresh: d.refresh };
  notify();
}

function go(tab, extra) {
  act((next) => {
    if (next.tab === 'activity' && tab !== 'activity') {
      next.looked = next.now;
      next.events.forEach((e) => { e.fresh = false; });
    }
    Object.assign(next, { tab, modal: null }, extra);
  });
}

const openDialog = (modal) => act((next) => { next.modal = modal; });
const askStop = (ids, title, why) => openDialog({ kind: 'stop', ids, off: [], title, why });

function askSession(id) {
  const s = find(d, id);
  if (!s) return;
  askStop(owned(d, id).map((p) => p.id), `Stop ${s.project}?`, `${s.agent} and everything it started on the ${s.branch} branch. Untick a program to leave it on.`);
}

function askLeft() {
  const left = leftovers(d);
  if (!left.length) return;
  const by = [...new Set(left.map((p) => p.leftBy))];
  const what = left.every((p) => p.port) ? 'server' : 'program';
  askStop(left.map((p) => p.id), `Stop ${many(left.length, `leftover ${what}`)}?`, by.length === 1
    ? `A finished ${by[0]} session left ${left.length === 1 ? 'this' : 'these'} on.`
    : `Finished sessions left these on: ${by.join(', ')}.`);
}

function askProc(id) {
  const p = d.procs.find((x) => x.id === id);
  if (!p) return;
  if (p.ai && find(d, p.owner)) {
    askSession(p.owner);
    return;
  }
  askStop([id], `Stop ${p.name}${p.detail ? ` (${p.detail})` : ''}?`, p.leftBy ? `A finished ${p.leftBy} session left this on.` : consequence(d, p));
}

export const store = {
  get d() { return d; },
  get paused() { return paused; },
  setPaused(value) { paused = value; notify(); },
  subscribe(fn) { listeners.add(fn); return () => listeners.delete(fn); },
  act, reset, go, openDialog, askSession, askLeft, askProc,
  closeDialog: () => openDialog(null),
  startSession: (agent) => run(actions.startSession, agent),
  toggleVideo: () => run(actions.toggleVideo),
  leaveServer: () => run(actions.leaveServer),
  letAgentAsk: (id) => run(actions.letAgentAsk, id),
  answer: (id, reply) => run(actions.answer, id, reply),
  stopProcs: (ids) => run(actions.stopProcs, ids),
  endSession: (id) => run(actions.endSession, id),
  passHours,
  goTab(tab, extra) {
    go(tab, extra);
    document.getElementById('app').scrollIntoView({ block: 'start', behavior: calm() ? 'auto' : 'smooth' });
  },
  useStore() {
    const [, redraw] = useState(0);
    useEffect(() => store.subscribe(() => redraw((n) => n + 1)), []);
    return d;
  },
};
