const toward = (from, to) => {
  const length = Math.hypot(to[0] - from[0], to[1] - from[1]);
  return [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
};

function roundCorner(before, [x, y, radius], after) {
  const u = toward([x, y], before), v = toward([x, y], after);
  const half = Math.acos(u[0] * v[0] + u[1] * v[1]) / 2;
  const cut = radius / Math.tan(half), reach = radius / Math.sin(half), middle = Math.hypot(u[0] + v[0], u[1] + v[1]);
  return {
    start: [x + u[0] * cut, y + u[1] * cut],
    end: [x + v[0] * cut, y + v[1] * cut],
    centre: [x + (u[0] + v[0]) / middle * reach, y + (u[1] + v[1]) / middle * reach],
    radius,
    sweep: u[0] * v[1] - u[1] * v[0] < 0 ? 1 : 0,
  };
}

function arcPoints({ start, end, centre, radius }, steps = 24) {
  const from = Math.atan2(start[1] - centre[1], start[0] - centre[0]);
  let turn = Math.atan2(end[1] - centre[1], end[0] - centre[0]) - from;
  if (turn > Math.PI) turn -= 2 * Math.PI;
  if (turn < -Math.PI) turn += 2 * Math.PI;
  return Array.from({ length: steps }, (_, i) => {
    const angle = from + turn * (i + 1) / steps;
    return [centre[0] + radius * Math.cos(angle), centre[1] + radius * Math.sin(angle)];
  });
}

function road(vertices, closed) {
  const n = vertices.length, text = ([x, y]) => x.toFixed(1) + ' ' + y.toFixed(1);
  const points = [];
  let line = '', corners = '';
  vertices.forEach((vertex, i) => {
    const start = i ? 'L' : 'M';
    if (!closed && (i === 0 || i === n - 1)) { line += start + text(vertex); points.push(vertex); return; }
    const corner = roundCorner(vertices[(i + n - 1) % n], vertex, vertices[(i + 1) % n]);
    const arc = `A${corner.radius} ${corner.radius} 0 0 ${corner.sweep} ${text(corner.end)}`;
    line += start + text(corner.start) + arc;
    corners += 'M' + text(corner.start) + arc;
    points.push(corner.start, ...arcPoints(corner));
  });
  if (closed) { line += 'Z'; points.push(points[0]); }
  const at = [0];
  for (let i = 1; i < points.length; i++) at.push(at[i - 1] + Math.hypot(points[i][0] - points[i - 1][0], points[i][1] - points[i - 1][1]));
  return { line, corners, points, at, length: at[at.length - 1], closed };
}

function pointAt(path, distance) {
  const s = path.closed ? (distance % path.length + path.length) % path.length : Math.max(0, Math.min(path.length, distance));
  let low = 0, high = path.at.length - 1;
  while (high - low > 1) { const middle = (low + high) >> 1; if (path.at[middle] <= s) low = middle; else high = middle; }
  const k = (s - path.at[low]) / ((path.at[high] - path.at[low]) || 1), a = path.points[low], b = path.points[high];
  return [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
}

export function poseAt(path, distance) {
  const behind = pointAt(path, distance - 5), front = pointAt(path, distance + 5), [x, y] = pointAt(path, distance);
  return { x, y, angle: Math.atan2(front[1] - behind[1], front[0] - behind[0]) };
}

function nearest(path, [x, y]) {
  let best = 0, shortest = Infinity;
  for (let s = 0; s < path.length; s += 2) {
    const [px, py] = pointAt(path, s), far = Math.hypot(px - x, py - y);
    if (far < shortest) { shortest = far; best = s; }
  }
  return best;
}

function circuit(plan) {
  const track = road(plan.track, true), pit = road(plan.pit, false), half = plan.pitWidth / 2, between = plan.boxes[0] - plan.boxes[1];
  const posts = [plan.boxes[0] + between / 2, ...plan.boxes.map((x) => x - between / 2)];
  return {
    ...plan, track, pit,
    entry: nearest(track, plan.pit[0]),
    exit: nearest(track, plan.pit[plan.pit.length - 1]),
    boxes: plan.boxes.map((x) => nearest(pit, [x, plan.pitY])),
    boxLines: posts.map((x) => `M${x} ${plan.pitY + half}V${plan.pitY + 2}`).join(''),
  };
}

export const CIRCUITS = {
  wide: circuit({
    width: 1440, height: 520, roadWidth: 58, pitWidth: 46, kerb: 13, check: 58 / 8,
    track: [[126, 392, 66], [126, 272, 54], [58, 192, 54], [58, 44, 62], [610, 44, 46], [664, 90, 46], [776, 90, 46], [830, 44, 46], [1382, 44, 66], [1382, 212, 54], [1314, 292, 54], [1314, 392, 66]],
    pit: [[1200, 392], [1104, 462, 62], [336, 462, 62], [240, 392]], pitY: 462,
    boxes: [936, 828, 720, 612, 504], start: [610, 392],
    flags: [[706, 28], [1378, 338], [22, 286]], flagSize: 0.8,
    lane: 13, carLength: 70, pace: 1, leftover: { x: 54, y: 398, angle: -78, way: [0, 1], label: -52 },
  }),
  middle: circuit({
    width: 1024, height: 462, roadWidth: 46, pitWidth: 38, kerb: 11, check: 46 / 8,
    track: [[104, 346, 52], [104, 248, 44], [44, 178, 44], [44, 36, 50], [430, 36, 36], [470, 70, 36], [554, 70, 36], [594, 36, 36], [980, 36, 52], [980, 196, 44], [920, 266, 44], [920, 346, 52]],
    pit: [[830, 346], [752, 408, 50], [262, 408, 50], [184, 346]], pitY: 408,
    boxes: [674, 589, 504, 419, 334], start: [440, 346],
    flags: [[502, 18], [974, 304], [14, 252]], flagSize: 0.6,
    lane: 10, carLength: 58, pace: 0.75, leftover: { x: 46, y: 352, angle: -78, way: [0, 1], label: -44 },
  }),
  small: circuit({
    width: 768, height: 444, roadWidth: 44, pitWidth: 36, kerb: 10, check: 5.5,
    track: [[96, 332, 48], [96, 238, 40], [40, 172, 40], [40, 34, 46], [728, 34, 46], [728, 172, 40], [672, 238, 40], [672, 332, 48]],
    pit: [[612, 332], [548, 390, 46], [220, 390, 46], [156, 332]], pitY: 390,
    boxes: [456, 384, 312], start: [330, 332],
    flags: [[722, 290], [16, 244]], flagSize: 0.55,
    lane: 9.5, carLength: 54, pace: 0.62, leftover: { x: 40, y: 338, angle: -78, way: [0, 1], label: -42 },
  }),
  tall: circuit({
    width: 390, height: 348, roadWidth: 40, pitWidth: 34, kerb: 9, check: 5,
    track: [[40, 240, 38], [40, 36, 38], [350, 36, 32], [350, 84, 28], [262, 138, 28], [350, 192, 28], [350, 240, 32]],
    pit: [[306, 240], [262, 292, 34], [104, 292, 34], [60, 240]], pitY: 292,
    boxes: [222, 150], start: [180, 240],
    flags: [[92, 140]], flagSize: 0.8,
    lane: 8.5, carLength: 46, pace: 0.42, leftover: { x: 340, y: 316, angle: 172, way: [1, 0], label: -27 },
  }),
};

export function circuitFor(width) {
  if (width < 640) return 'tall';
  if (width < 960) return 'small';
  return width < 1180 ? 'middle' : 'wide';
}
