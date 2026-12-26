import { html } from './vendor/preact.js';
import { CarArt } from './car-art.js';
import { store } from './store.js';

const AGENTS = ['Claude', 'Codex', 'OpenCode'];
const TABS = { machine: 'Machine', agents: 'Agents', limits: 'Limits' };

export function Strip() {
  const d = store.useStore();
  const videoOpen = d.procs.some((p) => p.id === 'video');
  return html`
    <section class="strip" aria-label="Change something">
      <div class="strip-row">
        <div class="strip-group" role="group" aria-labelledby="send-out">
          <h2 id="send-out">Send out</h2>
          ${AGENTS.map((agent) => html`
            <button type="button" class="track-button soft send" onClick=${() => store.startSession(agent)}><${CarArt} agent=${agent} />${agent}</button>`)}
        </div>
        <div class="strip-group">
          <button type="button" class="track-button soft" aria-pressed=${videoOpen} onClick=${store.toggleVideo}>${videoOpen ? 'Close the video editor' : 'Open a video editor'}</button>
          <button type="button" class="track-button soft" onClick=${store.leaveServer}>Leave a dev server on</button>
          <button type="button" class="track-button soft" disabled=${d.busy} onClick=${() => store.passHours(3)}>Let 3 hours pass</button>
        </div>
      </div>
      <p class="strip-log" role="status">
        ${d.log ? d.log.text : 'Press anything. The cars and the app below change together.'}
        ${d.log && html` <button type="button" class="strip-link" onClick=${() => store.goTab(d.log.tab)}>See it in ${TABS[d.log.tab]}</button>`}
      </p>
    </section>`;
}
