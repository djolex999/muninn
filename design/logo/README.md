# Muninn logo variants

Generated 2026-11-21 on Kie.ai, model `gpt-image-2-6/flare-text-to-image`, 1:1, 1K, opaque.
Reference only: not wired into `src-tauri/icons`. `contact-sheet.png` shows every variant with the
mono glyph at 32 px and 16 px.

Each image prompt = mark + app suffix (`*-app.png`) or mark + mono suffix (`*-mono.png`).
Exact strings are in `prompts.json`.

| # | Direction | Mark prompt |
|---|---|---|
| 01 | Geometric | Minimal geometric raven head in right-facing profile, 5-7 flat angular facets, sharp beak, small red circle eye. |
| 02 | Sound wave | Raven in flight, wing feathers formed by vertical audio waveform bars; red dot eye. |
| 03 | Rune | Raven head from straight carved Elder Futhark strokes, echoing Odin's Ansuz rune; red dot eye. |
| 04 | Memory ring | Raven perched in one continuous circle that flows into its tail (memory loop, Norse knotwork); red dot eye. |
| 05 | Record eye | Bold rounded raven head silhouette whose eye is the red recording dot. |

**App suffix:** macOS squircle tile in deep charcoal (#1c1c1e), mark in off-white with one signal-red (#ff3b30)
accent, flat vector, no text.

**Mono suffix:** single solid black shape on white, no colour (eye as a white cut-out), no grey, bold enough
for 16 px.

**Switched 2026-11-22 (evening) to 02 Sound wave**, wired the same way (mono mark on the charcoal tile,
red dot over the eye cut-out, 44x44 tray template, 144 px `src/assets/muninn-icon.png`).
`04-wired-preview.png` shows the earlier pick.

**First pick 2026-11-22: 04 Memory ring** (`04-memory-ring-app.png`, `04-memory-ring-mono.png`).
Wired into `src-tauri/icons` the same day: the solid mono mark in off-white on the original charcoal tile,
with the eye as the red recording dot (`source-1024.png`, 32/128/256/512 PNGs, `icon.icns` via `iconutil`),
and `tray-idle.png` as a 44x44 black-on-transparent template with the eye cut out.
Preview: `04-wired-preview.png`. Still raster: a hand vector redraw would sharpen the 16-32 px sizes.

`01-geometric-mono-redeye.png` is the first mono attempt, before the suffix banned colour.

Before shipping a pick: vectorise the mark (these are raster), and make the menu bar template a
black-on-transparent PNG/PDF at 16/32 px (`iconAsTemplate`).
