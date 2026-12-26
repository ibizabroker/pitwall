import { AGENTS, NEW_PROJECTS, NEW_SERVERS, VIDEO_EDITOR } from './data.js';
import { clock, dayName, many, mem, pct } from './format.js';
import { addEvent, alive, demand, find, leftovers, level, MAX_SESSIONS, owned, pass, sample, topProc, waiting } from './sim.js';

const refuse = (d, text, tab) => { d.log = { text, tab }; return false; };
const memoryMove = (d, before) => `Memory went from ${before.toFixed(1)} to ${demand(d).toFixed(1)} GB`;

function noteMemory(d, before) {
  const after = level(d);
  if (after === before) return;
  const words = { fine: 'went back to normal', tight: 'got tight', full: 'got very tight' };
  addEvent(d, 'Memory', words[after], 'machine');
}

export function perform(d, action, ...args) {
  const before = level(d);
  if (action(d, ...args) === false) return false;
  pass(d, 1);
  noteMemory(d, before);
  for (let i = 0; i < 4; i++) sample(d);
  return true;
}

function freePort(d, wanted) {
  let port = wanted;
  while (d.procs.some((p) => p.port === port)) port++;
  return port;
}

function nextProject(d) {
  for (let i = 0; i < NEW_PROJECTS.length; i++) {
    const next = NEW_PROJECTS[(d.newSessions + i) % NEW_PROJECTS.length];
    if (!alive(d).some((s) => s.project === next.project)) {
      d.newSessions += i + 1;
      return next;
    }
  }
}

export function startSession(d, agent) {
  if (alive(d).length >= MAX_SESSIONS) return refuse(d, `${MAX_SESSIONS} agents is all that fits. Stop one first.`, 'agents');
  if (level(d) === 'full') {
    return refuse(d, `No room for another agent. ${leftovers(d).length ? 'Clean up the leftovers' : 'Stop something'} first.`, 'machine');
  }
  const kind = AGENTS[agent];
  const { project, branch, port: wanted } = nextProject(d);
  const id = `new${d.seq++}`;
  const before = demand(d);
  d.sessions.push({ id, project, branch, agent, term: kind.term, state: 'working', since: d.now, cost: 0.04, rate: kind.rate });
  d.procs.push({ id: `${id}ai`, name: agent, detail: '', owner: id, cpu: 13, mem: kind.mem, gpu: 0, since: d.now, ai: true, cmd: kind.cmd });
  if (agent !== 'OpenCode') {
    const port = freePort(d, wanted);
    d.procs.push({ id: `${id}dev`, name: 'Dev server', detail: 'Vite', kind: 'dev', owner: id, cpu: 24, mem: 520, gpu: 0, since: d.now, port, cmd: `vite --port ${port}` });
  }
  d.log = { text: `${project} started. ${memoryMove(d, before)}.`, tab: 'agents' };
}

export function toggleVideo(d) {
  const before = demand(d);
  const wasOpen = d.procs.some((p) => p.id === 'video');
  if (wasOpen) d.procs = d.procs.filter((p) => p.id !== 'video');
  else d.procs.push({ ...VIDEO_EDITOR, since: d.now });
  keepSelection(d);
  d.log = { text: `The video editor ${wasOpen ? 'closed' : 'opened'}. ${memoryMove(d, before)}.`, tab: 'machine' };
}

export function leaveServer(d) {
  const next = NEW_SERVERS.find((w) => !d.procs.some((p) => p.port === w.port));
  if (!next) return refuse(d, 'Enough servers are left on. Clean some up first.', 'agents');
  d.procs.push({ id: `left${d.seq++}`, name: next.name, detail: next.detail, kind: 'dev', owner: null, leftBy: next.by, leftAgent: 'Claude', cpu: 5, mem: next.mem, gpu: 0, port: next.port, since: d.now - 95, cmd: next.cmd });
  addEvent(d, next.by, 'ended and left 1 program on', 'sessions', { left: true });
  d.log = { text: `${next.by} ended, but its server is still on and holds ${mem(next.mem)}.`, tab: 'agents' };
}

export function letAgentAsk(d, id) {
  const s = id ? find(d, id) : alive(d).find((x) => x.state === 'working');
  if (!s || s.state !== 'working') return refuse(d, 'No agent is working right now. Send one out first.', 'agents');
  const why = s.agent === 'OpenCode' || d.asked % 2 ? 'done' : 'permission';
  Object.assign(s, { state: 'waiting', why, since: d.now, ask: d.asked++ });
  const ai = owned(d, s.id).find((p) => p.ai);
  ai.cpu = Math.max(1, ai.cpu - 9);
  addEvent(d, s.project, why === 'done' ? 'finished its turn' : 'is asking for permission', 'needs', { sid: s.id });
  d.log = { text: `${s.project} ${why === 'done' ? 'finished its turn' : 'asks for permission'} and waits for you.`, tab: 'agents' };
}

function settleNeeds(d, id) {
  for (const e of d.events) {
    if (e.sid !== id || e.kind !== 'needs') continue;
    Object.assign(e, { kind: 'sessions', text: e.text.replace('is asking', 'asked') });
  }
}

export function answer(d, id, reply) {
  const s = find(d, id);
  if (!s || s.state !== 'waiting') return false;
  const rests = reply === 'rest';
  Object.assign(s, { state: rests ? 'quiet' : 'working', since: d.now, why: null });
  if (!rests) owned(d, id).find((p) => p.ai).cpu += 9;
  settleNeeds(d, id);
  d.modal = null;
  const left = waiting(d).length;
  const others = left ? `${many(left, 'agent')} still waiting.` : 'Nobody is waiting for you.';
  d.log = { text: rests ? `${s.project} can rest now.` : `${s.project} is working again. ${others}`, tab: 'agents' };
}

function endOwner(d, ai) {
  const s = find(d, ai.owner);
  const rest = owned(d, s.id);
  for (const p of rest) Object.assign(p, { owner: null, leftBy: s.project, leftAgent: s.agent });
  s.state = 'ended';
  settleNeeds(d, s.id);
  if (d.carSel === s.id) d.carSel = null;
  addEvent(d, s.project, `ended${rest.length ? ` and left ${many(rest.length, 'program')} on` : ''}`, 'sessions', { left: rest.length > 0 });
  return s.project;
}

export function stopProcs(d, ids) {
  const gone = d.procs.filter((p) => ids.includes(p.id) && !p.mac && !p.keep);
  if (!gone.length) return false;
  const before = demand(d);
  d.procs = d.procs.filter((p) => !gone.includes(p));
  const ended = gone.filter((p) => p.ai).map((ai) => endOwner(d, ai));
  d.modal = null;
  keepSelection(d);
  const what = ended.length === 1 ? ended[0] : gone.length === 1 ? gone[0].name : many(gone.length, 'program');
  d.log = { text: `You stopped ${what}. ${memoryMove(d, before)}.`, tab: 'machine' };
}

export const endSession = (d, id) => stopProcs(d, owned(d, id).map((p) => p.id));

function keepSelection(d) {
  if (!d.procs.some((p) => p.id === d.sel)) d.sel = topProc(d).id;
}

export function quarterHour(d) {
  pass(d, 15);
  sample(d);
}

export function finishTime(d, usedBefore) {
  d.busy = false;
  const [was, is] = [pct(usedBefore), pct(d.used)];
  const week = was === is ? `is still at ${was}` : `went from ${was} to ${is}`;
  d.log = { text: `It is now ${dayName(d.now)}, ${clock(d.now)}. Claude's week ${week}.`, tab: 'limits' };
}
