import { alive, leftovers, level, many, MAX_SESSIONS, mem, owned, sum, waiting } from './sim.js';
import { store } from './store.js';

const AGENTS = ['Claude', 'Codex', 'OpenCode'];
const memoryOf = (d, session) => sum(owned(d, session.id), (p) => p.mem);

export function nextStep(d) {
  const [asking] = waiting(d);
  if (asking) {
    return {
      label: `Answer ${asking.project}`,
      why: 'It stopped and waits for your answer.',
      run() {
        store.act((next) => { next.carSel = asking.id; });
        store.openDialog({ kind: 'answer', id: asking.id });
      },
    };
  }

  const left = leftovers(d);
  if (left.length) {
    const owners = new Set(left.map((p) => p.leftBy));
    const who = owners.size === 1 ? `${left[0].leftBy} is done, but it still holds` : 'Finished agents still hold';
    return { label: 'Tow the leftover', why: `${who} ${mem(sum(left, (p) => p.mem))} of memory.`, run: store.askLeft };
  }

  const cars = alive(d);
  const [biggest] = cars.slice().sort((a, b) => memoryOf(d, b) - memoryOf(d, a));
  if (level(d) !== 'fine') {
    const [app] = d.procs.filter((p) => !p.mac && !p.keep && !p.owner).sort((a, b) => b.mem - a.mem);
    if (app) return { label: `Close ${app.id === 'video' ? 'the video editor' : app.name}`, why: `Memory is short and it holds ${mem(app.mem)}.`, run: () => store.askProc(app.id) };
    if (biggest) return { label: `Stop ${biggest.project}`, why: `Memory is short and it holds ${mem(memoryOf(d, biggest))}.`, run: () => store.askSession(biggest.id) };
  }
  if (cars.length >= MAX_SESSIONS) {
    return { label: `Stop ${biggest.project}`, why: `The track is full, with ${many(cars.length, 'car')}.`, run: () => store.askSession(biggest.id) };
  }
  return { label: 'Send out a car', why: 'All clear. Add more until the yellow flags come out.', run: () => store.startSession(AGENTS[d.newSessions % AGENTS.length]) };
}
