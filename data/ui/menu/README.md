# Main menu assets

`perimeter.rgba`: 1672 × 941, RGBA8 sRGB, row-major, no header. Generated for
this project from the user's optical-layer moodboard on 2026-11-10. This is
background scenery only; text, selection, frames and controls are native UI.
Source generation: `exec-b5b058e4-2b0b-41d2-988d-2fffea15b410.png`.

`Oswald.ttf`: unmodified variable font from
https://github.com/google/fonts/tree/main/ofl/oswald . The OFL license is
included as `OFL-Oswald.txt`. Cyrillic is included. Font and image are embedded
in the executable; runtime downloads and installed system fonts are not needed
for the main menu.

`Handjet.ttf`: unmodified variable font from
https://github.com/google/fonts/tree/main/ofl/handjet . Its Cyrillic dot-matrix
readouts remain in small raster badges. License: `OFL-Handjet.txt`; downloaded
2026-11-13. All fonts are embedded; no runtime font fetch or host font
installation is required for the object controls.

Frame marks and selection arrows reuse the existing `data/ui/icons/plus.rgba`
and `chevron-right.rgba` 40 × 40 icons; these are native UI overlays.

The working UI from ADR-903 adds `RobotoCondensed.ttf`, variable Roboto Condensed from
https://github.com/google/fonts/tree/main/ofl/robotocondensed, embedded for
battle HUD and laboratory text. Cyrillic labels use weight 300; telemetry
uses explicit weight 400. Source and checksum: `out/ui-reference-detail-20261125/font-source.txt`.
Its license is `OFL-RobotoCondensed.txt` in the same source revision. In the
published `78a800bc` client, Oswald also supplies the standard HUD text.
