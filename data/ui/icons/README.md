# Laboratory UI icons

Lucide 0.468.0, https://github.com/lucide-icons/lucide/tree/0.468.0/icons.
The directory contains 44 sets of SVG, 40×40 PNG and RGBA8 files. The editor
generator covers the original 34 toolbar icons. The other sets serve newer UI
surfaces. Toolbar rendering uses stroke colour `#dce9f5` and 19 logical pixels.
The upstream ISC license is in LICENSE; Feather-derived portions are MIT.
No font glyph or emoji is used as an editor tool icon.

Run `python scripts/lab_ui_icons.py` to regenerate the toolbar set. Add `--large`
for the eight 192×192 event-library images in `large/`. The generator uses
Pillow and resvg-py as optional art tooling dependencies.
