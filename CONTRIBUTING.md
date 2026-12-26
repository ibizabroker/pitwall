# Contributing to pitwall

Bug reports and pull requests are welcome. If you plan a larger change, [open an issue](https://github.com/ibizabroker/pitwall/issues) first so we can agree on it before you write the code.

## Report a bug

[Open an issue](https://github.com/ibizabroker/pitwall/issues) and include:

- the output of `pitwall --version`, your operating system and your terminal
- what you did, what you expected and what happened
- a screenshot or the message pitwall printed, if there is one

`pitwall --json` can help, but it contains your folder, branch and program names. Remove anything private before you paste it.

## Build and run

You need [rustup](https://rustup.rs), Git and a C compiler. In the repository, rustup installs the Rust version named in `rust-toolchain.toml`.

```sh
git clone https://github.com/ibizabroker/pitwall
cd pitwall
cargo run
```

A release build goes to `target/release/pitwall`.

```sh
cargo build --release --locked
```

A pitwall that is already running keeps its background helper, and a build with the same version number talks to it. After a change to the helper, restart it with `cargo run -- daemon --restart`.

## Check your change

Run these before you open a pull request.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## How the code is laid out

| Folder | What is in it |
|---|---|
| `crates/pitwall-core` | System readings, agent sessions, limits, terminal switching and the background helper |
| `crates/pitwall-cli` | The app, `pitwall line` and `--json` |
| `site` | The [live demo](https://ibizabroker.github.io/pitwall/), which [has its own notes](site/README.md) |
| `xtask` | The maintenance tool that refreshes the built-in price list |

## Rules

- pitwall makes no network calls. A change that adds one will not be merged.
- pitwall never edits an agent's files or settings.
- Tests use made-up data. Never commit a real transcript, path, email address or process list.
- The code has no comments, so use clear names.

## Commits

Commits follow [Conventional Commits](https://www.conventionalcommits.org), for example `fix(tui): keep the chosen row in view`.

## Pull requests

Write two sections, as in the [template](.github/pull_request_template.md). "Summary" says what changes and why. "Test Plan" says how you checked it, with the commands you ran or what you saw on screen.
