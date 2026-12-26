import { useEffect, useLayoutEffect, useRef, useState } from './vendor/preact.js';
import { CIRCUITS, circuitFor } from './geometry.js';
import { Race } from './race.js';
import { store } from './store.js';

const pageWidth = () => document.documentElement.clientWidth;
const move = (x, y) => `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`;
const CENTRED = 'translate(-50%, -50%)';

export function useRace() {
  const [, setDraws] = useState(0);
  const [kind, setKind] = useState(() => circuitFor(pageWidth()));
  const [race] = useState(() => new Race(store.d, CIRCUITS[kind]));
  const stage = useRef(null), leftover = useRef(null), truck = useRef(null);
  const nodes = useRef(new Map()).current, scale = useRef(1), wake = useRef(() => {});
  const redraw = () => setDraws((n) => n + 1);

  function paint() {
    for (const { car, x, y, angle, labelX, labelY, named } of race.places(scale.current, store.paused)) {
      const node = nodes.get(car.id);
      if (!node) continue;
      node.root.style.transform = move(x, y);
      node.body.style.transform = `${CENTRED} rotate(${angle.toFixed(3)}rad)`;
      node.label.classList.toggle('car-unnamed', !named);
      node.label.style.transform = `${move(labelX, labelY)} ${CENTRED}`;
    }
    if (!leftover.current) return;
    const { x, y, truckAngle, truckAhead } = race.towPlaces(scale.current);
    leftover.current.style.transform = move(x, y);
    if (truck.current) truck.current.style.transform = `${CENTRED} rotate(${truckAngle}rad) translateX(${truckAhead.toFixed(1)}px)`;
  }

  useLayoutEffect(() => {
    scale.current = stage.current.clientWidth / race.circuit.width;
    stage.current.style.setProperty('--car', `${race.circuit.carLength * scale.current}px`);
    paint();
  });

  useEffect(() => store.subscribe(() => {
    race.sync(store.d, store.paused);
    redraw();
    wake.current();
  }), []);

  useEffect(() => {
    const watch = new ResizeObserver(() => {
      const next = circuitFor(pageWidth());
      if (race.circuit !== CIRCUITS[next]) race.resize(CIRCUITS[next], store.paused);
      setKind(next);
      redraw();
    });
    watch.observe(stage.current.parentElement);
    return () => watch.disconnect();
  }, []);

  useEffect(() => {
    let frame = 0, last = 0, onScreen = true;
    const tick = (now) => {
      const seconds = last ? Math.min(0.05, (now - last) / 1000) : 0;
      last = now;
      if (race.step(seconds)) redraw();
      paint();
      frame = requestAnimationFrame(tick);
    };
    const update = () => {
      const run = onScreen && !document.hidden && !store.paused;
      if (run === Boolean(frame)) return;
      cancelAnimationFrame(frame);
      last = 0;
      frame = run ? requestAnimationFrame(tick) : 0;
    };
    wake.current = update;
    const seen = new IntersectionObserver(([entry]) => { onScreen = entry.isIntersecting; update(); });
    seen.observe(stage.current);
    document.addEventListener('visibilitychange', update);
    update();
    return () => { cancelAnimationFrame(frame); seen.disconnect(); document.removeEventListener('visibilitychange', update); };
  }, []);

  return { race, circuit: CIRCUITS[kind], kind, stage, leftover, truck, nodes };
}
