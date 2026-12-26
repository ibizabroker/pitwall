import { clamp, sample } from '../sim.js';
import { store } from '../store.js';

export function startReadings(app) {
  let onScreen = false;
  new IntersectionObserver(([entry]) => { onScreen = entry.isIntersecting; }).observe(app);

  function read() {
    if (onScreen && !document.hidden && !store.paused) {
      store.act((d) => {
        d.wob = clamp(d.wob * 0.6 + (Math.random() - 0.5) * 5, -4, 4);
        sample(d);
      });
    }
    setTimeout(read, store.d.refresh * 1000);
  }
  setTimeout(read, store.d.refresh * 1000);
}
