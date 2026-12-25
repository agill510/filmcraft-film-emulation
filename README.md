# Film Emulation for FilmCraft

One video effect that gives footage the look of film: grain, halation, bloom, film breath, film damage,
overscan and gate weave.

![35mm overscan: the full film frame with its perforations](docs/images/film-emulation/overscan.jpg)

FilmCraft can't load plugins, so this is a modified copy of the whole app with the effect built in. It is
**unofficial**: based on [FilmCraft](https://github.com/storytold/filmcraft) 0.21.1 by the ArtCraft team, who
don't make or support this version. Please report problems with it [here](../../issues), not to them.

## Install (Mac with Apple silicon)

1. Download the DMG from [Releases](../../releases/latest).
2. Quit FilmCraft, open the DMG and drag FilmCraft onto Applications. If you already have FilmCraft, this
   replaces it. Your projects and settings stay.
3. The app isn't notarized by Apple, so macOS blocks it the first time. Try to open it once, then go to
   System Settings › Privacy & Security and click **Open Anyway**.
4. In the Effects panel, search for "film emulation" and drag it onto a clip or an adjustment layer.

FilmCraft's own updater offers the official version, which doesn't have this effect. Skip those updates to
keep it.

## The effects

Each one has its own switch. The settings here are stronger than the defaults, so the effects are easy to see.
The footage is FilmCraft's generated demo scenes.

| | |
|---|---|
| **No effect**<br>![No effect](docs/images/film-emulation/before.jpg) | **Film grain**<br>![Film grain](docs/images/film-emulation/film-grain.jpg) |
| **Halation**<br>![Halation: a red-orange glow around bright areas](docs/images/film-emulation/halation.jpg) | **Bloom**<br>![Bloom: a soft glow from bright areas](docs/images/film-emulation/bloom.jpg) |
| **Film damage**<br>![Film damage: dust, hairs and scratches](docs/images/film-emulation/film-damage.jpg) | **Overscan**<br>![Overscan: the film edge and perforations](docs/images/film-emulation/overscan.jpg) |

**Film breath** (before and after)

![Film breath: exposure, contrast and colour drifting over time](docs/images/film-emulation/film-breath.gif)

**Gate weave** (before and after)

![Gate weave: the picture moving slightly in the gate](docs/images/film-emulation/gate-weave.gif)

The [guide](docs/film-emulation.md) explains every section. The code is in
[`film.rs`](crates/render/src/vfx/film.rs), and its controls are in
[`effect/vfx.rs`](crates/project/src/effect/vfx.rs).

## Limits

- It runs on the CPU: about 20 frames per second for a 1080p export on the Mac it was built on.
- The look is its own model. It isn't matched to any film stock or to another product.
- The download is for Apple silicon Macs only. On other systems, build it from source.

## Build from source

```bash
cargo run --release -p filmcraft
```

Everything else about the editor is in the [original README](https://github.com/storytold/filmcraft#readme).

## License

MIT or Apache-2.0, at your option, the same as FilmCraft: [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE). Copyright (c) 2026 ArtCraft Team and the FilmCraft contributors. See
[NOTICE](NOTICE) and [ATTRIBUTION.md](ATTRIBUTION.md) for the bundled fonts and other assets.
