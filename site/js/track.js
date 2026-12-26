import { html, useLayoutEffect, useRef } from './vendor/preact.js';
import { CarArt, LeftoverArt, TruckArt } from './car-art.js';
import { CarPanel, carStatus, selectCar, shownCar } from './car-panel.js';
import { Circuit } from './circuit.js';
import { nextStep } from './next-step.js';
import { find, leftovers, level } from './sim.js';
import { store } from './store.js';
import { useRace } from './use-race.js';

const GITHUB = 'https://github.com/ibizabroker/pitwall';
const FLAGS = { tight: 'Yellow flag, memory is tight', full: 'Red flag, memory is full' };

export function Track() {
  const { race, circuit, kind, stage, leftover, truck, nodes } = useRace();
  const d = store.d, memory = level(d), panel = useRef(null), shown = shownCar(d);
  const pick = (id) => {
    selectCar(id);
    requestAnimationFrame(() => panel.current.scrollIntoView({ block: 'nearest' }));
  };
  return html`
    <section class="track track-${kind}" aria-label="The race track">
      <${Header} memory=${memory} />
      <div class="arena">
        <${Lead} d=${d} />
        <div class="stage" ref=${stage} style=${{ aspectRatio: `${circuit.width} / ${circuit.height}` }}>
          <${Circuit} circuit=${circuit} memory=${memory} />
          ${(race.hasLeftover || race.towing !== null) && html`<${Leftover} d=${d} circuit=${circuit} towing=${race.towing !== null} root=${leftover} truck=${truck} />`}
          ${race.cars.map((car) => html`<${Car} key=${car.id} car=${car} session=${find(d, car.id)} status=${find(d, car.id) && carStatus(d, find(d, car.id))}
            picked=${shown?.id === car.id} nodes=${nodes} race=${race} pick=${pick} />`)}
        </div>
        <div class="panel-place" ref=${panel}><${CarPanel} d=${d} /></div>
      </div>
    </section>`;
}

const Header = ({ memory }) => html`
  <header class="track-header">
    <a class="brand" href="./"><img src="./pitwall.svg" width="40" height="40" alt="" />pitwall</a>
    <p class="flag-note" role="status">${FLAGS[memory] && html`<span class="flag-chip flag-${memory}">${FLAGS[memory]}</span>`}</p>
    <div class="track-tools">
      <button type="button" class="track-button ink" onClick=${() => store.setPaused(!store.paused)}>${store.paused ? 'Play' : 'Pause'}</button>
      <button type="button" class="track-button ink" onClick=${store.reset}>Reset</button>
      <a class="track-button ink github" href=${GITHUB}>GitHub</a>
    </div>
  </header>`;

function Lead({ d }) {
  const next = nextStep(d);
  return html`
    <div class="lead">
      <h1>Watch your machine like a race engineer</h1>
      <p>Each car is an agent on your computer, and the harder it works, the faster it goes.</p>
      <div class="next-step" aria-live="polite">
        <button type="button" class="track-button ink" onClick=${next.run}>${next.label}</button>
        <span>${next.why}</span>
      </div>
    </div>`;
}

function Car({ car, session, status, picked, nodes, race, pick }) {
  const root = useRef(null), label = useRef(null), asks = session?.state === 'waiting';
  const text = asks ? `${car.project} needs you` : car.project;
  useLayoutEffect(() => {
    nodes.set(car.id, { root: root.current, body: root.current.querySelector('.car-art'), label: label.current });
    return () => nodes.delete(car.id);
  }, []);
  useLayoutEffect(() => { car.labelWidth = label.current.offsetWidth; }, [text, race.circuit]);
  const press = (event) => { if (event.pointerType === 'mouse' && event.button === 0) pick(car.id); };
  return html`
    <button type="button" ref=${root} disabled=${!session} aria-label="${car.project}, ${car.agent}${status ? `, ${status}` : ''}" aria-pressed=${picked}
      class="car ${asks ? 'car-needs' : ''} ${picked ? 'car-picked' : ''} ${session ? '' : 'car-gone'}"
      onPointerDown=${press} onClick=${() => pick(car.id)}
      onMouseEnter=${() => race.hover(car.id)} onMouseLeave=${() => race.hover(null)} onFocus=${() => race.hover(car.id)} onBlur=${() => race.hover(null)}>
      <span class="car-hit"></span>
      <${CarArt} agent=${car.agent} />
      <span class="car-label" ref=${label}>${text}</span>
    </button>`;
}

const Leftover = ({ d, circuit, towing, root, truck }) => html`
  <button type="button" ref=${root} class="car car-leftover" disabled=${towing} onClick=${store.askLeft}
    aria-label=${towing ? 'The leftover car is towed away' : `Leftover car, ${leftovers(d).length} programs still running`}>
    <span class="car-hit"></span>
    <span class="leftover-body" style=${{ transform: `rotate(${circuit.leftover.angle}deg)` }}><${LeftoverArt} /></span>
    ${towing && html`<span class="truck" ref=${truck}><${TruckArt} /></span>`}
    <span class="car-label" style=${{ transform: `translate(-50%, -50%) translateY(calc(var(--car) * ${circuit.leftover.label / circuit.carLength}))` }}>${towing ? 'towed' : 'leftover'}</span>
  </button>`;
