<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/branding/launcher.webp" />
    <img src="docs/branding/launcher-animated.webp" alt="The PeaceCraft III launcher: a gold and black shield hangs over a river valley at sunset. Choosing The Frozen Throne turns the embers to snow and grows icicles on the shield." width="100%" />
  </picture>
</p>

<h1 align="center">PeaceCraft III</h1>

<p align="center">
  <strong>Warcraft III: The Frozen Throne, rebuilt in Rust and Bevy.</strong><br />
  It loads the models, maps, sounds and mission scripts from your own copy of the game.
</p>

<p align="center">
  <a href="https://maci0.github.io/peacecraft3-demo/"><strong>Try the menus in your browser</strong></a>
  &nbsp;·&nbsp; <a href="#quick-start">Quick start</a>
  &nbsp;·&nbsp; <a href="#what-works-today">What works today</a>
  &nbsp;·&nbsp; <a href="#how-it-works">How it works</a>
  &nbsp;·&nbsp; <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <a href="https://github.com/maci0/peacecraft3/releases/latest"><img src="https://img.shields.io/github/v/tag/maci0/peacecraft3?sort=semver&amp;label=release&amp;labelColor=17191c&amp;color=b8892f" alt="Latest release" /></a>
  <a href="https://github.com/maci0/peacecraft3/actions/workflows/desktop-builds.yml"><img src="https://github.com/maci0/peacecraft3/actions/workflows/desktop-builds.yml/badge.svg" alt="Desktop builds" /></a>
</p>

PeaceCraft III recreates version **1.29b**, the last stable legacy release, and
aims to look, sound and play exactly like it. Even menu layouts, colours and game
rules are read from your MPQ archives at runtime. No Blizzard assets are
committed.

The finish line is the community's maps. DotA, Footman Frenzy and custom
campaigns have to run unmodified, scripts and all.

## In the game

![Thrall selected beside his camp in the Prologue, with the minimap, unit panel and command card](docs/screenshots/campaign.png)

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/main-menu.png" alt="The Reign of Chaos main menu in the rain" /><br /><sub>Main menu</sub></td>
    <td width="50%"><img src="docs/screenshots/chapter-selection.png" alt="Campaign and chapter selection, with Thrall in a storm behind it" /><br /><sub>Campaign selection</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/research-menu.png" alt="Thrall's hero skill menu" /><br /><sub>Hero skills</sub></td>
    <td width="50%"><img src="docs/screenshots/quest-log.png" alt="The quest log listing the tasks for Establish a Base" /><br /><sub>Quest log</sub></td>
  </tr>
</table>

<sub>Rendered by PeaceCraft III 0.26.1 plus later fixes on 2026-12-30 from a
local 1.29.2.9231 install, and not compared with the original client.
<a href="docs/screenshots/README.md">Capture details and rendering limits</a>.</sub>

## What works today

PeaceCraft III is in development. You can explore the menus and start campaign
missions, but you can't yet play the campaign from start to finish.

| | Today | Still open |
| --- | --- | --- |
| **Campaign** | 31 of 33 tested chapters run their first 64 seconds of game time without errors ([0.26.0](docs/releases/0.26.0.md)). Human chapters 1 and 2 reached their scripted Victory in 0.6.0. | Finishing every chapter |
| **Menus** | Main menu, campaign selection, options and credits | Saving and loading, replays and custom games ([full list](docs/menu-acceptance.md)) |
| **Custom maps** | Readers for maps, object data, triggers and JASS | Running community maps unmodified |
| **Multiplayer** | Deterministic simulation and a lockstep server, both tested | Joining a game with a real 1.29b client |
| **Platforms** | Linux from source, [Windows and macOS builds](docs/build-desktop.md) | The [browser demo](docs/pages-demo.md) has partial menus only |

The [tracker](TRACKER.md) records every open item, and the
[plan](PLAN.md) defines what counts as faithful.

## Quick start

You need your own Warcraft III Legacy **1.29.2.9231** install and
[rustup](https://rustup.rs/), which picks the pinned Rust version by itself.

On Linux, install the build libraries first:

```sh
sudo apt install pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libudev-dev libx11-dev
```

Windows needs the MSVC build tools and Windows SDK, and macOS needs
`xcode-select --install`. The [build guide](docs/build-desktop.md) covers both.

```sh
git clone https://github.com/maci0/peacecraft3.git
cd peacecraft3
make doctor            # names anything that is missing
cargo fetch --locked   # downloads the dependencies once

export PEACECRAFT3_INSTALL="/path/to/Warcraft III (Legacy)"
cargo run --release --locked --offline -p peacecraft3
```

The launcher at the top of this page opens. Choose an edition and press **Play**
for the startup cinematic, which you can skip, and then the main menu. The
cinematic needs `ffmpeg` on your `PATH`; without it, the menu opens directly.

<details>
<summary>How the game finds your install</summary>

`PEACECRAFT3_INSTALL` comes first. If it is unset or unrecognized, the app tries
`PEACECRAFT3_LEGACY_DIR`, then host-specific paths, and finally the relative path
`wc3/game/app`.

</details>

## How it works

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#17191c", "primaryTextColor": "#f1e4c3", "primaryBorderColor": "#b8892f", "lineColor": "#b8892f", "fontSize": "16px"}, "flowchart": {"wrappingWidth": 320}}}%%
flowchart TB
    install[("Your install<br/>MPQ archives")] --> sources["Archives<br/>pcx-mpq, pcx-assets"]
    sources --> art["Models and textures<br/>pcx-mdl, pcx-blp, pcx-tga"]
    sources --> maps["Maps and terrain<br/>pcx-map, pcx-tera"]
    sources --> data["Units, items and tables<br/>pcx-objects, pcx-slq"]
    sources --> scripts["JASS and triggers<br/>pcx-script, pcx-trig"]
    maps --> sim["Fixed-tick simulation<br/>pcx-sim"]
    data --> sim
    scripts --> play["Mission runtime<br/>pcx-play"]
    sim --> play
    art --> gfx["Bevy rendering<br/>pcx-gfx"]
    maps --> gfx
    play --> game(["PeaceCraft III"])
    gfx --> game
    classDef gold fill:#b8892f,stroke:#f1d58a,color:#17191c
    class install,game gold
```

Each kind of game file has its own reader. The simulation knows nothing about
Bevy or real time: the same seed and inputs give the same world, which is what
multiplayer and replays depend on.

Where the original's behaviour can't be read from its files, it is measured from
the 1.29b client. The [reverse-engineering notes](docs/re-notes/) keep the
evidence.

## Contributing

`make doctor` checks your setup, `make test` is the everyday loop, and
`make verify` runs every gate before a push. The default tests need no game
files, display or sound. Start with [CONTRIBUTING.md](CONTRIBUTING.md), and report
vulnerabilities through [SECURITY.md](SECURITY.md).

## License

The project's code is `MIT OR Apache-2.0`. Warcraft III belongs to Blizzard
Entertainment, which has no part in this project.
