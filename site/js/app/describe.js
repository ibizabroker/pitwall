import { blocked, dur, find } from '../sim.js';

const WAITS = { permission: 'Asking for permission', done: 'Finished its turn' };

const ABOUT = {
  app: () => 'An app on this Mac.',
  browser: () => 'A web browser.',
  dev: (project) => `Lets you see ${project} in your browser while it is being built.`,
  tests: (project) => `Checks that ${project} works as it should.`,
  shell: () => 'A small command-line tool.',
};
const IF_STOPPED = {
  app: "Work you haven't saved in it may be lost.",
  browser: "Work you haven't saved in it may be lost.",
  dev: 'Stopping it closes the preview.',
  tests: 'Stopping it ends the tests.',
  shell: 'Stopping it also stops what it started.',
};

export const isResting = (d, s) => s.state === 'quiet' || (s.state === 'working' && s.agent === 'Claude' && blocked(d));

export function doing(d, s) {
  const age = d.now - s.since;
  const time = dur(age < 60 ? age : Math.floor(age / 60) * 60);
  if (s.state === 'waiting') return { text: WAITS[s.why], tone: 'flag' };
  if (isResting(d, s)) return { text: `Quiet for ${time}`, tone: 'mute' };
  return { text: `Working ${time}`, tone: 'mint' };
}

export function belongsTo(d, p) {
  const s = p.owner && find(d, p.owner);
  if (s) return s.project;
  if (p.leftBy) return `Left by ${p.leftBy}`;
  return p.mac ? 'System' : 'Not from an agent';
}

export function startedBy(d, p) {
  const s = p.owner && find(d, p.owner);
  if (s) return `${s.agent} in ${s.project}, ${s.branch}`;
  if (p.leftBy) return `${p.leftAgent} in ${p.leftBy}, now ended`;
  return p.from || 'The system';
}

export function consequence(d, p) {
  if (p.ai) return 'Stopping it ends the session and what it started.';
  if (p.mac) return 'This belongs to the system, so pitwall leaves it alone.';
  if (p.keep) return 'It stays on in this demo, because agents run inside it.';
  const s = p.owner && find(d, p.owner);
  return s ? `${IF_STOPPED[p.kind]} ${s.agent} itself keeps running.` : IF_STOPPED[p.kind];
}

export function about(d, p) {
  const s = p.owner && find(d, p.owner);
  const project = s ? s.project : p.leftBy;
  const what = p.ai ? `An AI coding agent working in ${project}.` : p.what || ABOUT[p.kind](project);
  return { what, note: consequence(d, p) };
}
