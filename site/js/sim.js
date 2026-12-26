import { clamp, CORES, dayOf, sum } from './format.js';

export { fresh } from './data.js';
export { clock, cpuShare, dur, mem, money, pct, many, clamp, sum } from './format.js';

export const TOTAL_GB = 16;
export const SPILL_GB = 15.4;
export const WEEK = 10080;
export const MAX_SESSIONS = 9;

export const FIVE_HOUR_PACE = 4.15;

export const alive = (d) => d.sessions.filter((s) => s.state !== 'ended');
export const find = (d, id) => d.sessions.find((s) => s.id === id && s.state !== 'ended');
export const owned = (d, id) => d.procs.filter((p) => p.owner === id);
export const leftovers = (d) => d.procs.filter((p) => p.leftBy);
export const waiting = (d) => alive(d).filter((s) => s.state === 'waiting').sort((a, b) => b.since - a.since);
export const demand = (d) => sum(d.procs, (p) => p.mem) / 1024;
export const cpuNow = (d) => clamp(sum(d.procs, (p) => p.cpu) / CORES + d.wob, 2, 100);
export const blocked = (d) => d.used >= 100 || d.used5 >= 100;
export const topProc = (d) => d.procs.filter((p) => !p.mac).sort((a, b) => b.cpu - a.cpu)[0];

export function level(d) {
  const gb = demand(d);
  if (gb >= SPILL_GB) return 'full';
  return gb >= 12 ? 'tight' : 'fine';
}

const rateOf = (d) => (blocked(d) ? 0 : sum(alive(d).filter((s) => s.state === 'working'), (s) => s.rate));

export function outlook(d) {
  const rate = rateOf(d);
  const end = d.weekStart + WEEK;
  const at = rate ? d.now + (100 - d.used) / rate * 60 : Infinity;
  return { rate, end, at, runs: d.used < 100 && at < end, hoursLeft: (end - d.now) / 60 };
}

export function outlook5(d) {
  const pace = rateOf(d) * FIVE_HOUR_PACE;
  const at = pace ? d.now + (100 - d.used5) / pace * 60 : Infinity;
  return { at, runs: d.used5 < 100 && at < d.reset5 };
}

export function addEvent(d, who, text, kind, extra) {
  d.events.unshift({ id: 100 + d.seq++, t: d.now, who, text, kind, fresh: true, ...extra });
}

const RENEWED = 'renewed, so the full limit is back';

function noteLimit(d, who, before, after) {
  for (const n of [50, 75, 90, 100]) {
    if (before < n && after >= n) addEvent(d, who, n === 100 ? 'is used up' : `passed ${n}% used`, 'limits');
  }
}

function renew(d) {
  if (d.now >= d.reset5) {
    d.used5 = 0;
    d.reset5 += 300;
    addEvent(d, 'Claude 5 hours', RENEWED, 'limits');
  }
  if (d.now >= d.weekStart + WEEK) {
    d.weekStart += WEEK;
    d.used = 0;
    d.hist = [[d.now, 0]];
    addEvent(d, 'Claude week', RENEWED, 'limits');
  }
}

function startNewDay(d) {
  d.sessions = d.sessions.filter((s) => s.state !== 'ended');
  d.sessions.forEach((s) => { s.cost = 0; });
}

function restartClaude(d) {
  for (const s of d.sessions) if (s.agent === 'Claude' && s.state === 'working') s.since = d.now;
}

export function pass(d, minutes) {
  for (let left = minutes; left > 0; left -= 15) {
    const step = Math.min(left, 15);
    const hours = step / 60;
    const rate = rateOf(d);
    const { used, used5 } = d;
    const wasBlocked = blocked(d);
    const day = dayOf(d.now);
    d.now += step;
    if (dayOf(d.now) !== day) startNewDay(d);
    d.used = Math.min(100, used + rate * hours);
    d.used5 = Math.min(100, used5 + rate * FIVE_HOUR_PACE * hours);
    for (const s of alive(d)) {
      if (s.state !== 'working' || (s.agent === 'Claude' && !rate)) continue;
      s.cost += (s.rate ? s.rate * 0.62 : 0.25) * hours;
      if (s.agent === 'Codex') d.codex = Math.min(100, d.codex + 0.4 * hours);
    }
    d.hist.push([d.now, d.used]);
    noteLimit(d, 'Claude week', used, d.used);
    noteLimit(d, 'Claude 5 hours', used5, d.used5);
    renew(d);
    if (blocked(d) !== wasBlocked) restartClaude(d);
  }
}

export function sample(d) {
  const cpu = cpuNow(d);
  const last = d.heat[d.heat.length - 1];
  const aim = 48 + 0.63 * Math.min(cpu, 46) + 0.24 * Math.max(0, cpu - 46);
  d.cpuHist = d.cpuHist.slice(1).concat(cpu);
  d.heat = d.heat.slice(1).concat(last + clamp(aim - last, -3, 3));
}
