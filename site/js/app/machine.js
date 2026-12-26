import { html } from '../vendor/preact.js';
import { alive, clamp, cpuNow, demand, leftovers, level, many, mem, owned, pct, SPILL_GB, sum, topProc, TOTAL_GB } from '../sim.js';
import { store } from '../store.js';
import { Grid, Headline, heightOf, Line, Meter, Pair, points, Reading, Scale, series } from './parts.js';

const CHIP = 'Apple M3';
const HOT = 85, WARM = 70;
const heatWord = (t) => (t >= HOT ? 'Hot' : t >= WARM ? 'Warm' : 'Cool');
const HEAT_TONE = { Hot: 'red', Warm: 'ink', Cool: 'mint' };

function headline(d, cpu, heat) {
  const lv = level(d), hot = heat >= HOT, flat = cpu >= 90;
  const busy = hot ? `The processor is hot${cpu < 60 ? `, but only ${pct(cpu)} busy` : ' too'}.` : flat ? 'The processor is flat out too.' : CHIP;
  if (lv === 'full') return { text: 'Memory is almost full', tone: 'red', first: "Close something you don't need. Until then, apps can be slow.", then: busy };
  if (lv === 'tight') return { text: 'Memory is getting tight', tone: 'flag', first: 'Everything still works. Freeing some will help keep it quick.', then: busy };
  if (hot) return { text: 'The processor is hot', tone: 'red', first: 'It slows down by itself if it gets too hot.', then: CHIP };
  if (flat) return { text: 'The processor is flat out', tone: 'flag', first: 'Other apps can feel slow until it has less to do.', then: CHIP };
  return { text: 'Your Mac is running well', tone: 'mint', first: 'Memory, heat and the processor are all fine.', then: CHIP };
}

function memoryUsers(d) {
  const apps = d.procs.filter((p) => !p.owner && !p.leftBy && p.id !== 'macos').map((p) => ({
    name: p.name, kind: p.mac ? 'part of macOS' : p.kind === 'dev' ? 'dev server' : 'app', mb: p.mem, open: () => store.go('processes', { sel: p.id, filter: 'all', q: '' }),
  }));
  const sessions = alive(d).map((s) => ({
    name: s.project, kind: `${s.agent} session`, mb: sum(owned(d, s.id), (p) => p.mem), open: () => store.openDialog({ kind: 'session', id: s.id }),
  }));
  const left = leftovers(d);
  const from = new Set(left.map((p) => p.leftBy));
  const rest = left.length ? [{ name: 'Leftovers', kind: from.size > 1 ? `${from.size} projects` : left[0].leftBy, mb: sum(left, (p) => p.mem), flag: true, open: store.askLeft }] : [];
  return [...apps, ...sessions, ...rest].sort((a, b) => b.mb - a.mb).slice(0, 6);
}

function fixFor(d) {
  const left = leftovers(d);
  if (!left.length) return null;
  return {
    title: level(d) === 'fine' ? 'Not needed any more?' : 'Quickest fix',
    text: `Stop ${many(left.length, 'leftover')}`, label: `Free up ${mem(sum(left, (p) => p.mem))}`,
  };
}

function Memory({ d }) {
  const need = demand(d);
  const taken = Math.min(need, SPILL_GB);
  const rest = TOTAL_GB - taken;
  const squeezed = Math.max(0, (taken - 8) * 0.65);
  const segments = [
    ['In use', taken - squeezed, 'by open apps', 'var(--flag)'],
    ['Compressed', squeezed, 'squeezed to fit', 'var(--squeezed)'],
    ['Cached', rest * 0.81, 'can be reused', 'var(--cached)'],
    ['Free', rest * 0.19, '', 'var(--track)'],
  ];
  const lv = level(d);
  const tone = { fine: 'mint', tight: 'flag', full: 'red' }[lv];
  const users = memoryUsers(d);
  const fix = fixFor(d);
  return html`
    <section class="card ${lv === 'fine' ? '' : `is-${tone}`}">
      <div class="pair wrap"><h4>Memory</h4>${need > SPILL_GB && html`<span class="mute">${mem((need - SPILL_GB) * 1024)} more is parked on the disk</span>`}<b class=${tone}>${taken.toFixed(1)} of ${TOTAL_GB} GB taken</b></div>
      <div class="segments" aria-hidden="true">
        ${segments.map(([, gb, , background]) => html`<span style=${{ width: `${gb / TOTAL_GB * 100}%`, background }}></span>`)}
      </div>
      <div class="parts">
        ${segments.map(([name, gb, note, background]) => html`
          <div><b><span class="swatch" aria-hidden="true" style=${{ background }}></span>${name}</b><b>${gb.toFixed(1)} GB</b><span class="mute">${note}</span></div>`)}
      </div>
      <div class="${fix ? 'split' : 'whole'} rule">
        <div>
          <h4>Who is using it</h4>
          ${users.map((u) => html`
            <button class="user row" type="button" onClick=${u.open}>
              <b>${u.name}</b><span class="mute nowrap wide">${u.kind}</span><${Meter} value=${pct(u.mb / users[0].mb * 100)} flag=${u.flag} /><span class="right nowrap">${mem(u.mb)}</span>
            </button>`)}
        </div>
        ${fix && html`<div class="fix">
          <h4>${fix.title}</h4>
          <p class="mute">${fix.text}</p>
          <button class="btn gold" type="button" onClick=${store.askLeft}>${fix.label}</button>
        </div>`}
      </div>
    </section>`;
}

function Processor({ d, cpu }) {
  const top = topProc(d);
  const line = points(series(d.cpuHist, 0, 100));
  const cores = (name, note, curves) => html`
    <div><b>${name}</b><div class="mute">${note}</div>${curves.map((x) => html`<${Reading} value=${pct(100 * (cpu / 100) ** x)} />`)}</div>`;
  return html`
    <section class="card last">
      <div class="cpu">
        <div>
          <div class="pair wrap" style="justify-content: flex-start; align-items: center">
            <h4>Processor</h4><b>${pct(cpu)} busy</b><span class="mute">${top.name} is using the most</span>
            <button class="link" type="button" onClick=${() => store.go('processes', { sel: top.id, filter: 'all', sort: 'cpu', q: '' })}>See it</button>
          </div>
          <div class="chart">
            <${Scale} />
            <div class="plot is-cpu">
              <svg viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="Processor use over the last 5 minutes">
                <${Grid} /><polygon points=${`0,100 ${line} 100,100`} fill="currentColor" opacity=".2" /><${Line} at=${line} />
              </svg>
              <span class="point" style=${{ left: '100%', top: `${heightOf(cpu, 0, 100)}%` }}></span>
            </div>
            <span></span><div class="pair mute"><span>5 minutes ago</span><span>now</span></div>
          </div>
        </div>
        <div class="cores">
          ${cores('Fast cores', 'heavy work', [0.32, 0.44, 0.57, 0.77])}
          ${cores('Saver cores', 'light work', [1.246, 1.69, 2.01, 2.53])}
        </div>
      </div>
    </section>`;
}

function RestOfMac({ d, cpu, heat }) {
  const word = heatWord(heat);
  const gpu = clamp(sum(d.procs, (p) => p.gpu), 2, 100);
  const watts = [['Processor', cpu * 0.2 + 0.4], ['Graphics', gpu * 0.13], ['Memory', 2.2]];
  const most = Math.max(18, watts[0][1] * 1.6);
  const busy = alive(d).filter((s) => s.state === 'working').length;
  return html`
    <section class="card side">
      <h4>The rest of this Mac</h4>
      <div>
        <${Pair} name="Heat" value=${`${Math.round(heat)}° ${word}`} tone=${HEAT_TONE[word]} />
        <p class="mute">The processor. Graphics is ${Math.round(48 + gpu * 0.52)}°.<br />This Mac has no fan to cool it.</p>
        <div class="plot is-heat ${HEAT_TONE[word]}">
          <svg viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="Heat over the last 5 minutes"><${Line} at=${points(series(d.heat, 58, 100))} /></svg>
          <span class="point" style=${{ left: '100%', top: `${heightOf(heat, 58, 100)}%` }}></span>
        </div>
        <div class="pair mute"><span>${Math.round(d.heat[0])}° 5 minutes ago</span><span>now</span></div>
      </div>
      <div class="rule"><${Pair} name="Graphics" value=${pct(gpu)} /><${Meter} value=${pct(gpu)} /></div>
      <div class="rule">
        <${Pair} name="Power" value=${`${Math.round(sum(watts, ([, w]) => w))} W`} />
        ${watts.map(([name, w]) => html`<div class="power mute"><span>${name}</span><${Meter} value=${pct(w / most * 100)} /><span class="right">${w.toFixed(1)} W</span></div>`)}
      </div>
      <div class="rule"><${Pair} name="Battery" value="100% Full" /><p class="mute">Charged 417 times so far.</p></div>
      <div class="rule">
        <b>Network</b>
        <div class="pair"><span class="mute">↓ Coming in</span><b>${busy * 40} KB/s</b></div>
        <div class="pair"><span class="mute">↑ Going out</span><b>${busy * 4 + 2} KB/s</b></div>
      </div>
    </section>`;
}

export function Machine({ d }) {
  const cpu = cpuNow(d);
  const heat = d.heat[d.heat.length - 1];
  return html`
    <${Headline} ...${headline(d, cpu, heat)} />
    <div class="with-side">
      <div class="column"><${Memory} d=${d} /><${Processor} d=${d} cpu=${cpu} /></div>
      <${RestOfMac} d=${d} cpu=${cpu} heat=${heat} />
    </div>`;
}
