<div align="center">

<img src="assets/pitwall.svg" width="112" height="112" alt="pitwall icon: a yellow steering wheel with two gauges on its screen">

# pitwall

Watch your machine like a race engineer.

[![CI status](https://github.com/ibizabroker/pitwall/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ibizabroker/pitwall/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/ibizabroker/pitwall)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/ibizabroker/pitwall?label=release&color=2a4438)](https://github.com/ibizabroker/pitwall/releases/latest)
[![Platforms: macOS, and Linux as an experiment](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20(experimental)-2a4438)](#platform-support)
[![Oldest supported Rust version](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Fibizabroker%2Fpitwall%2Fmain%2FCargo.toml&query=%24.workspace.package%5B%27rust-version%27%5D&label=rust&suffix=%2B&color=2a4438)](#install)

[Live demo](https://ibizabroker.github.io/pitwall/) ·
[Install](#install) ·
[Quick start](#quick-start) ·
[Configuration](#configuration) ·
[Privacy](#privacy)

</div>

![The Machine tab. The headline says that memory is getting tight. Below it, a bar splits 16 GB of memory, a list names the sessions and apps using the most, and a button offers to free 1.1 GB by stopping two leftover programs.](assets/machine.webp)

pitwall is a terminal app that shows what your computer is doing. You see memory, processor, heat, power and every running program, and you can stop a program from the same screen.

Coding agents often leave programs behind. An agent starts a dev server or a test watcher, the session ends, and the program keeps running and holds on to its memory and its port. pitwall lists what agent sessions left on and offers to stop it.

Check out the [live demo](https://ibizabroker.github.io/pitwall/) in your browser. The data in it and in the pictures here is made up.

## Features

### Your computer

- The Machine tab tells you in a sentence whether something is wrong, such as memory running out or the processor running hot, and lists the sessions and apps behind it.
- Memory, processor, heat, fans, power, battery, graphics and network readings appear where your system reports them.
- The Processes tab lists everything that is running under readable names, with an app and its helper processes in one row. You can search by app or project, sort by any column and stop your own programs.
- The Activity tab keeps seven days of memory warnings and agent events. It only records what happens while pitwall is running.

### Leftover programs and ports

When an agent session ends and programs it started are still running, pitwall shows them with their age, memory and ports, and you can stop them there.

pitwall has to be running when the session ends, because it works out what belonged to a session by watching it. A program that started just before the agent quit can be missed, and OpenCode leftovers are not detected. Those programs still show up in Processes.

For now, ports are listed only for agents and the programs they started. You can see whether each port is open to other devices on your network.

### Coding agents

The Agents tab lists open sessions with their project, branch, state, processor use, memory and cost. Memory and processor use include the programs the session started. "Go to it" switches to the terminal where the agent is running.

![The Agents tab. Two agents need attention, one that finished its turn and one that asks for permission. Five other sessions are listed below, followed by two leftover dev servers with a button to clean them up.](assets/agents.webp)

The Limits tab shows how much of each Claude and Codex limit you have used, and when it will run out if you keep the same pace.

![The Limits tab. A chart shows the weekly Claude limit at 43% used and predicts that it runs out tomorrow afternoon, five days before it renews.](assets/limits.webp)

| | Claude Code | Codex | OpenCode |
|---|:---:|:---:|:---:|
| Sessions, with project and branch | Yes | Yes | Yes |
| Working, or finished its turn | Yes | Yes | Yes |
| Asking for permission | Yes | Yes | No |
| Tokens and cost | Yes | Yes | Yes |
| Limits and forecast | Yes | Yes | No |
| Programs it started, ports and leftovers | Yes | Yes | No |

Agents don't say when they are waiting, so pitwall works it out from the files they write and from how busy their programs are. It can be wrong. The cost is an estimate from token counts and a price list built into pitwall, or the agent's own total where it saves one. On a subscription it is not what you pay.

Accounts kept in separate folders, such as `~/.claude-work` or `~/.codex-work`, are found and get their own limits.

<details>
<summary>Which terminals "Go to it" can switch to</summary>

| How close it gets | Terminals |
|---|---|
| The exact pane | Rex, WezTerm, kitty with `listen_on` set, tmux, and on macOS iTerm2 and Ghostty |
| The exact tab | Apple Terminal, Konsole |
| The app | Alacritty, Warp, VS Code, Cursor, Windsurf, and on Linux GNOME Terminal and JetBrains |

Rex, WezTerm, kitty and Konsole need their command-line tool on your `PATH`. On Linux, bringing an app forward needs `wmctrl` on X11, or sway or Hyprland. Inside Zellij or GNU screen, pitwall can switch if it runs in the same session as the agent.

When pitwall can't switch, it tells you where to look. On macOS the system may ask once whether your terminal can control the other app.

</details>

## Install

With [Homebrew](https://brew.sh), on macOS 15 or later on Apple silicon, and on Linux (x86_64 and arm64) as an experiment. You don't need Rust.

```sh
brew install ibizabroker/tap/pitwall
```

Or build it with Cargo. You need [Rust](https://rustup.rs) 1.100 or later and a C compiler. On macOS the compiler comes with the Xcode command line tools.

```sh
cargo install --locked --git https://github.com/ibizabroker/pitwall
```

Cargo puts the `pitwall` program in `~/.cargo/bin`.

To update, run `brew upgrade pitwall`, or run the Cargo command again. A newer version of pitwall replaces an older background helper by itself.

## Quick start

```sh
pitwall
```

The first run opens a welcome page. Press Enter to get to the Machine tab.

1. Read the headline at the top. If memory or the processor is in trouble, it says so, and the list under it shows who is using the most.
2. Press <kbd>3</kbd> for Processes. Type part of an app or project name, open the row and stop it if you don't need it.
3. If you use a coding agent, press <kbd>2</kbd> for Agents. Sessions that are already open show up without any setup, and "Go to it" takes you to one that is waiting.

pitwall asks you before it stops anything. It then asks the program to quit, and forces it if it is still running after 3 seconds. It only stops programs that belong to your user, and leaves the system's own programs alone.

## Keys

You can click every button, tab and row, and scroll with the wheel. To select text, hold Shift while you drag, or Option in some Mac terminals.

| Key | What it does |
|---|---|
| Arrow keys, <kbd>Tab</kbd>, <kbd>j</kbd> <kbd>k</kbd> | Move between things you can press |
| <kbd>Enter</kbd> or <kbd>Space</kbd> | Press the selected one |
| <kbd>Esc</kbd> | Go back |
| <kbd>1</kbd> to <kbd>5</kbd> | Machine, Agents, Processes, Limits, Activity |
| <kbd>/</kbd> | Search sessions, programs, settings and screens |
| <kbd>,</kbd> | Settings |
| <kbd>?</kbd> | Help |
| <kbd>Page Up</kbd> <kbd>Page Down</kbd> <kbd>Home</kbd> <kbd>End</kbd> | Scroll |
| <kbd>q</kbd> or <kbd>Ctrl</kbd>+<kbd>C</kbd> | Quit |

## Commands

| Command | What it does |
|---|---|
| `pitwall` | Open the app |
| `pitwall line` | Print a one-line status |
| `pitwall line --tmux` | Print it with tmux colours |
| `pitwall line --format '<template>'` | Choose which fields to print |
| `pitwall --json` | Print one reading as JSON |
| `pitwall --json --watch` | Print a reading per line until you stop it |
| `pitwall --json --no-daemon` | Take the reading without the background helper |

A status line looks like this.

```text
claude 7d 43% pace 11% ↻6d5h cpu 46% mem warn 2 waiting
```

To put it in tmux, add this to `~/.tmux.conf`.

```tmux
set -g status-right '#(pitwall line --tmux)'
```

`pitwall line --help` lists the template fields. The JSON carries a `schema` number, now `1`, which goes up if a field is renamed or removed.

The app, `line` and `--json` get their readings from a background helper over a socket that only your user can open. The helper starts when needed and exits two minutes after it was last used.

## Configuration

Press <kbd>,</kbd> to change settings in the app. They are saved to `~/.config/pitwall/config.toml`, on macOS too, or to `$XDG_CONFIG_HOME/pitwall/config.toml` if that variable is set. The file is optional, and these are the defaults.

```toml
# Limit levels that add a warning: any of 50, 75, 90 and 100. [] turns warnings off.
thresholds = [50, 75, 90, 100]

# How often to refresh while you are looking.
interval = "1s"

# How long the background helper stays after its last use.
idle_exit = "2m"

# Run the claude and codex commands to ask for fresh limits.
live_checks = true

# Include account emails in --json.
show_account_email = false

# Show full commands in a program's details and in --json. They can contain passwords.
full_cmd = false

# "racing-green", "paper" or "terminal", which uses your terminal's own colours.
theme = "racing-green"

mouse = true

# Draw cards and charts as images: "auto", "on" or "off".
graphics = "auto"

[line]
format = "{usage} cpu {cpu} mem {mem} {waiting} {alert}"
```

Close and reopen pitwall after editing the file by hand.

<details>
<summary>Flags and environment variables</summary>

Every option except `format` can be set for one run with a flag, such as `--theme paper`, `--no-mouse` or `--no-live-checks`. `pitwall line` has `--format`. The flags for `thresholds`, `interval`, `idle_exit` and `live_checks` configure the background helper, so they only apply when that command is the one that starts it. `--config <path>` reads a different file.

| Variable | What it does |
|---|---|
| `PITWALL_GRAPHICS` | Sets `graphics`, overriding the file |
| `PITWALL_STATE_DIR` | Keeps saved history in another folder |
| `PITWALL_SOCKET` | Moves the helper's socket. Its folder must have mode 0700. |

With `graphics = "auto"`, pitwall asks the terminal whether it can show images. Inside tmux, Zellij and GNU screen, and in terminals without image support, it draws with text.

</details>

## Platform support

| Platform | Status |
|---|---|
| macOS 15 or later on Apple silicon | Supported |
| Linux on x86_64 and arm64 | Experimental |
| macOS on Intel, Windows | Not supported |

Linux is experimental right now. If something looks wrong, please [open an issue](https://github.com/ibizabroker/pitwall/issues).

The window needs to be at least 40 columns by 12 rows.

## Privacy

pitwall makes no network connections of its own. It has no telemetry, account or update check, and the price list ships inside the program.

To get current limits it runs your own `claude` or `codex` command in the background, which contacts its service with the sign-in you already have. pitwall asks only for usage and sends no prompt. This happens while the app or `--json --watch` is open, about once a minute with limits on screen and every five minutes otherwise. It is on by default. To turn it off, set "Ask each agent for fresh limits" to Off in Settings, and pitwall shows the last numbers the agents saved.

pitwall reads the list of running programs, their ports, the Git branch of each session's folder, and the files Claude Code, Codex and OpenCode keep on your computer, including conversations. It takes tokens, costs, limits and state from those files and never edits your agents' files or settings.

On disk it keeps limit readings, seven days of activity, and token counts with a note of how far it has read each Claude Code conversation. These records include folder names but no conversation text, and only your user can read them.

Account emails never appear in the app, and `--json` leaves them out unless you turn on `show_account_email`. Full commands can hold passwords and keys, so they stay hidden unless you turn on `full_cmd`. Look over JSON output before you share it, because it always contains folder, branch and program names.

## Uninstall

Quit pitwall, wait two minutes for the helper to exit, and remove the program.

```sh
brew uninstall pitwall        # if you installed with Homebrew
cargo uninstall pitwall-cli   # if you installed with Cargo
```

To remove your settings and history too, delete these folders.

| | macOS | Linux |
|---|---|---|
| Settings | `~/.config/pitwall` | `~/.config/pitwall` |
| History | `~/Library/Application Support/pitwall` | `~/.local/state/pitwall` |

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build, test and send a change.

## License

[MIT](LICENSE)
