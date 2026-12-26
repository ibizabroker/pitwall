export const START = 1122;

export const COMMANDS = ['npm run db:migrate', 'git push', 'git pull'];

export const AGENTS = {
  Claude: { term: 'Rex', cmd: 'claude', mem: 410, rate: 0.8 },
  Codex: { term: 'Ghostty', cmd: 'codex', mem: 240, rate: 0 },
  OpenCode: { term: 'VS Code', cmd: 'opencode', mem: 220, rate: 0 },
};

export const NEW_PROJECTS = [
  { project: 'search-api', branch: 'typo-fixes', port: 4000 },
  { project: 'billing', branch: 'invoices', port: 4100 },
  { project: 'blog', branch: 'new-posts', port: 4321 },
  { project: 'admin-panel', branch: 'dark-mode', port: 4200 },
  { project: 'chat-widget', branch: 'emoji-picker', port: 4300 },
  { project: 'reports', branch: 'csv-export', port: 4400 },
  { project: 'login-page', branch: 'passkeys', port: 4500 },
  { project: 'image-cache', branch: 'main', port: 4600 },
  { project: 'newsletter', branch: 'signup-form', port: 4700 },
];

export const NEW_SERVERS = [
  { name: 'Component preview', detail: 'Storybook', cmd: 'storybook dev', port: 6006, mem: 610, by: 'design-kit' },
  { name: 'Dev server', detail: 'Vite', cmd: 'vite --port 5180', port: 5180, mem: 455, by: 'old-prototype' },
  { name: 'Dev server', detail: 'Next.js', cmd: 'next dev --port 3005', port: 3005, mem: 720, by: 'event-page' },
  { name: 'Dev server', detail: 'Astro', cmd: 'astro dev', port: 4322, mem: 390, by: 'changelog' },
];

export const VIDEO_EDITOR = {
  id: 'video', name: 'Video editor', detail: '', kind: 'app', owner: null, cpu: 276, mem: 2870, gpu: 41,
};

const session = (id, project, branch, agent, term, state, since, cost, rate, extra) =>
  ({ id, project, branch, agent, term, state, since, cost, rate, ...extra });
const proc = (id, name, detail, owner, cpu, mem, extra) =>
  ({ id, name, detail, owner, cpu, mem, gpu: 0, since: 700, kind: 'dev', ...extra });

const sessions = () => [
  session('store', 'storefront', 'checkout-fix', 'Claude', 'Rex', 'waiting', 1118, 3.18, 0.45, { why: 'permission' }),
  session('docs', 'docs-site', 'redesign', 'Claude', 'Rex', 'working', 1120, 1.44, 0.85),
  session('ml', 'ml-pipeline', 'eval-v2', 'Claude', 'Ghostty', 'working', 1096, 6.07, 1.5),
  session('mobile', 'mobile-app', 'main', 'OpenCode', 'VS Code', 'working', 1121, 0.31, 0),
  session('api', 'api-gateway', 'rate-limits', 'Codex', 'Ghostty', 'working', 1111, 0.92, 0),
];

const procs = () => [
  proc('blender', 'Blender', '', null, 200, 1838, { kind: 'app', gpu: 38 }),
  proc('chrome', 'Chrome', '', null, 38, 1434, { kind: 'browser', gpu: 5 }),
  proc('window', 'Window drawing', '', null, 24, 310, { gpu: 5, mac: true, cmd: 'WindowServer', what: 'Draws everything you see on screen.' }),
  proc('macos', 'macOS', 'system', null, 16, 3231, { mac: true, cmd: 'kernel_task', what: 'Part of the system.' }),
  proc('rex', 'Rex', 'terminal', null, 12, 290, { kind: 'app', keep: true }),
  proc('docs-dev', 'Dev server', 'Next.js', 'docs', 22, 780, { port: 3000, cmd: 'next dev --port 3000' }),
  proc('docs-ai', 'Claude', '', 'docs', 8, 390, { ai: true, cmd: 'claude' }),
  proc('docs-sh', 'Helper shells', 'all 3', 'docs', 1, 40, { kind: 'shell', cmd: 'zsh -c' }),
  proc('ml-py', 'Tests', 'pytest', 'ml', 14, 1741, { kind: 'tests', cmd: 'python -m pytest' }),
  proc('ml-ai', 'Claude', '', 'ml', 4, 400, { ai: true, cmd: 'claude' }),
  proc('mob-dev', 'App server', 'Metro', null, 7, 420, { from: 'OpenCode', cmd: 'metro start', what: "Serves a mobile app's code to the phone or simulator." }),
  proc('mob-ai', 'OpenCode', '', 'mobile', 2, 220, { ai: true, cmd: 'opencode' }),
  proc('api-ai', 'Codex', '', 'api', 6, 240, { ai: true, cmd: 'codex' }),
  proc('api-dev', 'Web server', 'uvicorn', 'api', 4, 235, { port: 8080, cmd: 'uvicorn main:app --port 8080' }),
  proc('st-dev', 'Dev server', 'Vite', 'store', 3, 148, { port: 5173, cmd: 'vite --host' }),
  proc('st-test', 'Tests', 'vitest', 'store', 1, 78, { kind: 'tests', cmd: 'vitest' }),
  proc('st-ai', 'Claude', '', 'store', 2, 177, { ai: true, cmd: 'claude' }),
  proc('st-sh', 'Helper shells', 'all 3', 'store', 0, 9, { kind: 'shell', cmd: 'zsh -c' }),
  proc('left-next', 'Dev server', 'Next.js', null, 1, 690, { port: 3001, leftBy: 'landing-page', leftAgent: 'Claude', since: 802, cmd: 'next dev --port 3001' }),
  proc('left-vite', 'Dev server', 'Vite', null, 3, 436, { port: 5174, leftBy: 'landing-page', leftAgent: 'Claude', since: 997, cmd: 'vite --port 5174' }),
];

const events = () => [
  { id: 1, t: 1118, who: 'storefront', text: 'is asking for permission', kind: 'needs', sid: 'store', fresh: true },
  { id: 2, t: 1109, who: 'api-gateway', text: 'finished its turn', kind: 'sessions', sid: 'api', fresh: true },
  { id: 3, t: 1104, who: 'Memory', text: 'got tight', kind: 'machine', fresh: true },
  { id: 4, t: 1068, who: 'storefront', text: 'opened port 5173 to the network', kind: 'sessions', sid: 'store' },
  { id: 5, t: 1025, who: 'landing-page', text: 'ended and left 2 programs on', kind: 'sessions', left: true },
  { id: 6, t: 1011, who: 'Claude 5 hours', text: 'renewed, so the full limit is back', kind: 'limits' },
  { id: 7, t: 940, who: 'Claude 5 hours', text: 'passed 75% used', kind: 'limits' },
  { id: 8, t: 890, who: 'Claude 5 hours', text: 'passed 50% used', kind: 'limits' },
  { id: 9, t: 852, who: 'Memory', text: 'went back to normal', kind: 'machine' },
];

export const fresh = () => ({
  now: START, seq: 0, tab: 'machine', modal: null, theme: 'green', refresh: 1,
  sessions: sessions(), procs: procs(), events: events(),
  looked: 1100, actFilter: 'all',
  weekStart: 0, used: 43, used5: 18, reset5: 1311, codex: 0, hist: [[0, 0], [START, 43]],
  cpuHist: [22, 25, 23, 24, 30, 38, 36, 35, 41, 52, 50, 49, 44, 47, 58, 63, 61, 55, 48, 51, 49, 46, 42, 45, 44, 46],
  heat: [63, 63, 64, 64, 65, 67, 68, 69, 71, 73, 74, 74, 75, 75, 76, 78, 79, 79, 78, 78, 78, 77, 77, 77, 77, 77],
  wob: 0, sel: 'docs-dev', filter: 'all', sort: 'cpu', q: '',
  carSel: 'store', newSessions: 0, newServers: 0, asked: 0, log: null, busy: false,
});
