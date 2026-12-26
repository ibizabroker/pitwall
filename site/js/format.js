export const CORES = 8;

const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

export const minuteOfWeek = (m) => m + 1200;
export const dayOf = (m) => Math.floor(minuteOfWeek(m) / 1440);
export const dayName = (m) => DAYS[dayOf(m) % 7];

export function clock(m) {
  const t = Math.round(minuteOfWeek(m)) % 1440;
  const hour = Math.floor(t / 60);
  const half = hour < 12 ? 'AM' : 'PM';
  return `${hour % 12 || 12}:${String(t % 60).padStart(2, '0')} ${half}`;
}
export const hourOf = (m) => clock(Math.round(m / 60) * 60).replace(':00', '');

export function dur(minutes) {
  const m = Math.max(1, Math.round(minutes));
  if (m < 60) return `${m} min`;
  if (m >= 1440) return many(Math.floor(m / 1440), 'day');
  return `${Math.floor(m / 60)} h${m % 60 && m < 600 ? ` ${m % 60} min` : ''}`;
}

export const mem = (mb) => (mb >= 1000 ? `${(mb / 1024).toFixed(1)} GB` : `${Math.round(mb)} MB`);
export const money = (n) => `$${n.toFixed(2)}`;
export const pct = (n) => `${Math.round(n)}%`;
export function cpuShare(percentOfCore) {
  const share = percentOfCore / CORES;
  return share > 0 && share < 0.5 ? '<1%' : pct(share);
}
export const many = (n, one, more = `${one}s`) => `${n} ${n === 1 ? one : more}`;
export const clamp = (n, low, high) => Math.min(high, Math.max(low, n));
export const sum = (list, of) => list.reduce((total, x) => total + of(x), 0);
