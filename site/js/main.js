import { html, render } from './vendor/preact.js';
import { App } from './app/app.js';
import { Dialogs } from './app/dialogs.js';
import { startReadings } from './app/readings.js';
import { Strip } from './strip.js';
import { Track } from './track.js';

const mount = (view, id) => render(html`<${view} />`, document.getElementById(id));

mount(Track, 'track');
mount(Strip, 'strip');
mount(App, 'app-root');
mount(Dialogs, 'dialog');
startReadings(document.getElementById('app'));
