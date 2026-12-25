# Film Emulation

One video effect (Effects panel › Video Effects › Stylize, id `film_emulation`) that puts a clip or an
adjustment layer through a film chain. Each section has its own switch. Film Damage and Overscan start off.

| Section | What it does |
|---|---|
| Film Grain | New grain on every frame, with its strength set separately for shadows, midtones and highlights |
| Halation | Red-orange glow around bright areas: light reflected back by the film base |
| Bloom | Soft neutral glow from bright areas |
| Film Breath | Exposure, contrast and colour drifting from frame to frame |
| Gate Weave | The picture moving and turning slightly in the gate; *Zoom to Hide Edges* keeps the frame covered |
| Film Damage | Dust, hairs, and scratches that last for many frames |
| Overscan | Pulls back to show the frame edge, perforations and neighbouring frames |

*Film Gauge* (Super 8, Super 16, 35mm, 65mm) scales the grain and weave and picks the strip Overscan
shows. *Random Seed* picks another pattern of everything random.

- Sizes are relative to a 1920×1080 frame, so 4K media, proxies and reduced playback resolution look alike.
- Rendering is deterministic: the same project, clip name and seed give the same frames.
- Weave and breath start over at each clip. For one continuous roll, put the effect on an adjustment layer.
- It renders on the CPU. If playback drops frames, lower the playback resolution or render previews.

The look is our own procedural model (`crates/render/src/vfx/film.rs`): no scanned film, LUTs or
measurements of other products.
