import { alive, blocked, leftovers, level, owned, sum } from './sim.js';
import { poseAt } from './geometry.js';
import { placeLabels } from './labels.js';

const FADE = 0.7, TOW = 2.8, HOVER = 1.4;
const SLOWED = { fine: 1, tight: 0.75, full: 0.35 };
const START_SPOTS = [0.36, 0.545, 0.13, 0.8, 0.68, 0.24, 0.9, 0.02, 0.45];

const around = (gap, length) => (gap % length + length) % length;
const ease = (from, to, k) => from + (to - from) * Math.min(1, k);

function effort(d, session) {
  if (session.state !== 'working' || (session.agent === 'Claude' && blocked(d))) return 0;
  return Math.min(1, Math.max(sum(owned(d, session.id), (p) => p.cpu) / 36, session.rate / 1.6));
}

export class Race {
  constructor(d, circuit) {
    this.circuit = circuit;
    this.cars = [];
    this.towing = null;
    this.hasLeftover = false;
    this.hovered = null;
    this.sync(d, true);
  }

  sync(d, atOnce) {
    const running = alive(d), opening = !this.cars.length;
    this.slowed = SLOWED[level(d)];
    running.forEach((session, i) => {
      let car = this.cars.find((c) => c.id === session.id && c.gone === null);
      if (!car) { car = this.newCar(session, opening && i); this.cars.push(car); }
      car.waiting = session.state === 'waiting';
      car.picked = session.id === d.carSel;
      car.effort = effort(d, session);
    });
    this.cars.forEach((car) => { if (car.gone === null && !running.some((s) => s.id === car.id)) car.gone = 0; });

    const left = leftovers(d).length > 0;
    if (left) this.towing = null;
    else if (this.hasLeftover) this.towing = 0;
    this.hasLeftover = left;
    if (atOnce) this.settle();
  }

  newCar({ id, project, agent }, spot) {
    const car = { id, project, agent, on: 'pit', at: 0, box: null, lane: -1, drift: -1, speed: 0, gone: null, labelY: null };
    if (spot !== false) return Object.assign(car, { on: 'track', at: START_SPOTS[spot % START_SPOTS.length] * this.circuit.track.length, speed: null });
    const box = this.freeBox();
    if (box < 0) return Object.assign(car, { on: 'track', at: this.freeSpot(car, this.circuit.exit) });
    return Object.assign(car, { box, at: this.circuit.boxes[box], lane: 1, drift: 1 });
  }

  settle() {
    this.towing = null;
    this.cars = this.cars.filter((c) => c.gone === null);
    this.cars.forEach((car) => {
      if (car.waiting && !this.isParked(car)) {
        const box = car.box ?? this.freeBox();
        if (box >= 0) this.park(car, box);
      } else if (!car.waiting && car.on === 'pit') {
        Object.assign(car, { on: 'track', box: null, lane: -1, drift: -1, speed: null });
        car.at = this.freeSpot(car, this.circuit.exit + this.circuit.carLength);
      }
    });
  }

  resize(circuit, atOnce) {
    const old = this.circuit;
    this.circuit = circuit;
    this.cars.forEach((car) => {
      car.labelY = car.labelSide = null;
      if (car.on === 'track') car.at *= circuit.track.length / old.track.length;
      else if (car.box !== null && car.box < circuit.boxes.length) car.at = circuit.boxes[car.box];
      else Object.assign(car, { on: 'track', box: null, at: this.freeSpot(car, circuit.exit) });
    });
    if (atOnce) this.settle();
  }

  freeBox() { return this.circuit.boxes.findIndex((_, box) => !this.cars.some((c) => c.on === 'pit' && c.box === box)); }
  isParked(car) { return car.on === 'pit' && car.box !== null && Math.abs(car.at - this.circuit.boxes[car.box]) < 1; }
  park(car, box) { Object.assign(car, { on: 'pit', box, at: this.circuit.boxes[box], lane: 1, drift: 1, speed: 0 }); }
  freeSpot(car, from) {
    const { track, carLength } = this.circuit;
    for (let step = 0; step < 40; step++) {
      const at = around(from + step * carLength / 2, track.length);
      const clear = this.cars.every((o) => o === car || o.on !== 'track' || Math.min(around(o.at - at, track.length), around(at - o.at, track.length)) > carLength * 1.4);
      if (clear) return at;
    }
    return from;
  }

  hover(id) { this.hovered = id && { id, left: HOVER }; }

  step(dt) {
    if (this.hovered && (this.hovered.left -= dt) <= 0) this.hovered = null;
    this.cars.forEach((car) => {
      if (car.on === 'track') this.driveTrack(car, dt); else this.drivePit(car, dt);
      car.drift = ease(car.drift, car.lane, dt * 3.2);
      if (car.gone !== null) car.gone += dt / FADE;
    });
    const count = this.cars.length;
    this.cars = this.cars.filter((c) => c.gone === null || c.gone < 1);
    if (this.towing !== null && (this.towing += dt / TOW) >= 1) { this.towing = null; return true; }
    return this.cars.length < count;
  }

  driveTrack(car, dt) {
    const { track, carLength, pace, entry } = this.circuit, length = track.length;
    const ahead = (a, b) => around(b - a, length);
    const others = this.cars.filter((o) => o !== car && o.on === 'track');
    const inLane = (lane, front, back) => others.some((o) => o.lane === lane && (ahead(car.at, o.at) < carLength * front || ahead(o.at, car.at) < carLength * back));

    let want = (46 + car.effort * 130) * pace * this.slowed;
    if (this.hovered?.id === car.id) want *= 0.12;
    if (car.waiting) want = Math.max(want, 230 * pace);

    const heldUp = others.some((o) => o.lane === -1 && ahead(car.at, o.at) < carLength * 2.1 && o.speed < want);
    if (car.lane === -1 && heldUp && !inLane(1, 1.4, 1.4)) car.lane = 1;
    else if (car.lane === 1 && !inLane(-1, 1.7, 1.4)) car.lane = -1;
    others.forEach((o) => {
      const gap = ahead(car.at, o.at) / carLength;
      if (o.lane === car.lane && gap < 1.25) want = Math.min(want, o.speed * (gap < 1.1 ? 0.5 : 0.97));
    });

    car.speed = car.speed === null ? want : ease(car.speed, want, dt * 2.6);
    const toEntry = ahead(car.at, entry), moved = car.speed * dt;
    car.at = around(car.at + moved, length);
    if (car.waiting && toEntry <= moved) {
      const box = this.freeBox();
      if (box >= 0) Object.assign(car, { on: 'pit', at: 0, box, lane: -1 });
    }
  }

  drivePit(car, dt) {
    const { track, pit, boxes, carLength, pace, exit } = this.circuit;
    const parking = car.waiting && car.box !== null && car.at <= boxes[car.box] + 1;
    const goal = parking ? boxes[car.box] : pit.length, left = goal - car.at;
    let want = 150 * pace;
    if (parking) {
      want = Math.min(want, 18 * pace + left * 1.6);
      if (left < 70 * pace) car.lane = 1;
    } else car.lane = -1;

    const gap = (a, b) => around(b - a, track.length);
    const mustYield = !parking && left < carLength && this.cars.some((o) => o.on === 'track' && (gap(o.at, exit) < carLength * 1.6 || gap(exit, o.at) < carLength * 1.2));
    const queued = this.cars.some((o) => o !== car && o.on === 'pit' && !this.isParked(o) && o.at > car.at && o.at - car.at < carLength * 1.2);
    if (mustYield || queued) want = 0;

    car.speed = ease(car.speed, want, dt * (want ? 3 : 14));
    car.at = Math.min(goal, car.at + car.speed * dt);
    if (car.box !== null && !parking && car.at > boxes[car.box] + carLength) car.box = null;
    if (left > 0.5) return;
    if (parking) this.park(car, car.box);
    else Object.assign(car, { on: 'track', at: exit, box: null });
  }

  places(scale, atOnce) {
    const { track, pit, lane } = this.circuit;
    const places = this.cars.map((car) => {
      const { x, y, angle } = poseAt(car.on === 'track' ? track : pit, car.at);
      const side = car.drift * lane * (car.on === 'track' ? 1 : 0.7);
      return { car, x: (x + Math.sin(angle) * side) * scale, y: (y - Math.cos(angle) * side) * scale, angle, side };
    });
    placeLabels(places, this.circuit, scale, atOnce);
    return places;
  }

  towPlaces(scale) {
    const { leftover, carLength } = this.circuit, t = this.towing, far = carLength * 3.6;
    const away = t === null ? 0 : Math.max(0, (t - 0.45) / 0.55) ** 2 * far;
    const coming = t === null ? far : (1 - Math.min(1, t / 0.4)) ** 2 * far;
    return {
      x: (leftover.x + leftover.way[0] * away) * scale,
      y: (leftover.y + leftover.way[1] * away) * scale,
      truckAngle: Math.atan2(leftover.way[1], leftover.way[0]),
      truckAhead: (coming + carLength * 0.94) * scale,
    };
  }
}
