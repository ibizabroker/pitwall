const LABEL_HEIGHT = 22;
const overlap = (a, b) => Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) * Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));
const covers = (label, taken) => taken.some((other) => overlap(label, other) > 0);
const box = (x, y, width, height) => ({ left: x - width / 2, right: x + width / 2, top: y - height / 2, bottom: y + height / 2 });

const rank = (car) => car.waiting * 2 + car.picked;

export function placeLabels(places, circuit, scale, atOnce) {
  const length = circuit.carLength * scale, across = circuit.width * scale, taken = [];
  const bodies = places.map((p) => {
    const lying = Math.abs(Math.cos(p.angle)), standing = Math.abs(Math.sin(p.angle));
    return box(p.x, p.y, length * (lying + standing * 0.45), length * (standing + lying * 0.45));
  });
  const order = places.map((_, i) => i).sort((a, b) => rank(places[b].car) - rank(places[a].car));

  for (const i of order) {
    const place = places[i], { car, x, y, angle } = place, width = car.labelWidth || 80;
    const gap = length * (0.24 + Math.abs(Math.sin(angle)) * 0.36) + LABEL_HEIGHT / 2 + 3;
    const natural = car.on === 'pit' || Math.cos(angle) * car.lane > 0 ? 1 : -1;
    const shift = Math.max(0, width / 2 + 4 - x) - Math.max(0, x + width / 2 + 4 - across);
    const cost = (side) => {
      const label = box(x + shift, y + side * gap, width, LABEL_HEIGHT);
      return taken.reduce((t, other) => t + 3 * overlap(label, other), 0) + bodies.reduce((t, body, j) => t + (j === i ? 0 : overlap(label, body)), 0) + Math.max(0, 4 - label.top) * width;
    };
    const penalty = (side) => cost(side) + (side === natural ? 0 : 200) - (side === car.labelSide ? 120 : 0);
    car.labelSide = car.waiting && car.on === 'pit' ? 1 : penalty(1) < penalty(-1) ? 1 : -1;

    const goal = car.labelSide * gap;
    car.labelY = car.labelY === null || atOnce ? goal : car.labelY + (goal - car.labelY) * 0.12;
    const label = box(x + shift, y + goal, width, LABEL_HEIGHT), now = box(x + shift, y + car.labelY, width, LABEL_HEIGHT);
    const room = !covers(label, taken) && !covers(now, taken);
    if (room) taken.push(label, now);
    Object.assign(place, { labelX: shift, labelY: car.labelY, named: room });
  }
}
