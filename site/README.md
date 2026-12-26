# pitwall demo site

A demo of pitwall for the browser, with made-up data: https://ibizabroker.github.io/pitwall/

Each car on the track is an AI agent, and the app below shows the same agents.

## Run it locally

From the top of the repository:

```sh
python3 -m http.server -d site
```

Then open http://localhost:8000. There is no build step. If the browser keeps showing an old version, reload with its cache turned off.

## Where things are

- `js/store.js`, `js/sim.js` and `js/actions.js`: the made-up computer that both halves of the page share
- `js/track.js` and `js/race.js`: the race track
- `js/app/`: the app's five tabs
- `js/vendor/` and `fonts/`: other people's work, with licences

A change to this folder goes live when it reaches `main`.
