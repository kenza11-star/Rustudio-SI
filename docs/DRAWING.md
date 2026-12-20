# Drawing Studio

A layered raster paint workspace with its own engine (`src/drawing`), usable from the
screen and, with full access, from MCP. It is the second workspace in the launcher
(see WORKSPACES.md): MCP calls to `draw_*` tools run only while it is the active one.

## What it has

- **Canvas**: up to 8192 px a side and 16.7 million pixels; paper color or transparent;
  resize (anchor or scale content), crop, flip, rotate 90; premultiplied RGBA8 layers.
- **Layers**: up to 64; visibility, opacity, 19 blend modes (normal, multiply, screen,
  overlay, darken, lighten, color dodge/burn, hard/soft light, difference, exclusion, add,
  subtract, divide, hue, saturation, color, luminosity), lock, transparency lock, clipping
  to the layer below, duplicate, move, merge down, flatten.
- **Brushes**: 30 presets in the usual families (dip pen, G-pen, felt pen, marker,
  highlighter, calligraphy, pencils, charcoal, crayon, chalk, round/flat/fan/oil/acrylic/
  watercolor brushes, airbrush, spray, splatter, stipple) plus eraser, soft eraser, smudge,
  blender and blur. Every parameter is editable: size, opacity (a per-stroke cap, as in
  Ibis Paint), flow, hardness, spacing, tip (round, square, bristle), angle and follow-
  direction, roundness, scatter and dab count, size/opacity/angle jitter, pen pressure ->
  size and opacity, stabilizer, start/end taper, paper grain, color mixing.
- **Tools**: brush, eraser, smudge, blur, paint bucket (tolerance, contiguous, all layers,
  expand), eyedropper, rectangle/ellipse/lasso/magic-wand selection (add, subtract,
  intersect, invert, feather, grow, shrink), move/rotate/scale/flip of a layer or the
  selection, line/rectangle/ellipse/polygon/star/bezier shapes (outline and fill),
  linear and radial gradients, symmetry (horizontal, vertical, both, radial 2-16),
  copy/cut/paste.
- **Filters**: gaussian blur, motion blur, sharpen, brightness/contrast, hue/saturation/
  lightness, invert, grayscale, posterize, threshold, levels, noise, pixelate.
- **History**: undo/redo (256 MB budget). One brush stroke, one MCP call, one fill is
  one step.
- **Files**: PNG and JPEG export, image import as a layer, and `.rsd` (JSON with one PNG
  per layer) to keep layers. Files go to the app's `drawings` folder by default.
- **Reference**: one picture to redraw, held beside the drawing (never in it or its
  history), centered on the canvas with its aspect kept. See "Redrawing a reference".
- **Autosave**: the drawing, reference, colors and palette are kept on disk and come
  back after a restart. See "Autosave".

## Layout

| File | Role |
| --- | --- |
| `doc.rs` | `Drawing`: layers, selection, symmetry, history, compositor |
| `brush.rs` | `Brush`, presets, `StrokeSession` (dab engine) |
| `blend.rs`, `color.rs`, `raster.rs` | blend modes, colors, polygon coverage |
| `fill.rs`, `select.rs`, `filters.rs`, `transform.rs` | the operations |
| `io.rs`, `b64.rs` | files and base64 |
| `access.rs` | which paths MCP may read or write |
| `reference.rs` | the reference picture: sampling, palette, comparison score |
| `viewfx.rs` | `draw_view` pictures: numbered grid, diff heat map, overlay, side by side |
| `persist.rs` | autosave and restore |
| `api.rs` | the MCP surface: 14 `draw_*` tools |
| `ui.rs` | the workspace screen (a thin layer over `api` and `StrokeSession`) |
| `mod.rs` | `Studio`: document, working brush, colors, palette, clipboard, UI state |

The engine has no GUI types. The screen calls `api::call` for everything except live
strokes, so a tap and an agent's tool call take the same path.

## MCP tools

`draw_info`, `draw_view` (returns the picture as a PNG image so the agent can see it),
`draw_canvas`, `draw_layer`, `draw_brush`, `draw_color`, `draw_stroke`, `draw_shape`,
`draw_fill`, `draw_select`, `draw_filter`, `draw_transform`, `draw_edit`, `draw_symmetry`.

- They belong to the permission group **Draw** (on by default; MCP window > permissions).
  Write calls follow the usual confirmation setting.
- They are CPU-only, so they also run while the app is in the background.
- Coordinates are canvas pixels, origin top-left. Pressure can be given per point.
- Typical agent loop: `draw_info`, `draw_canvas new`, `draw_layer add`, `draw_stroke` /
  `draw_shape` / `draw_fill`, `draw_view` to look, `draw_edit undo` to retry.

## Redrawing a reference

The 14 tools are unchanged in number; the reference is part of `draw_canvas`,
`draw_view`, `draw_info` and `draw_color`.

1. **Reference.** The person picks the picture on screen (File > Load reference), or an
   agent calls `draw_canvas {"action": "reference_set", "path" | "data", "canvas":
   "match"}`. `match` first makes an empty canvas of the picture's shape (`size` = long
   side); `keep` (default) centers it on the current canvas with bars around it
   (`reference.fit` says where; views show the bars light gray). The result lists the
   dominant colors.
2. **Analyze.** `draw_view {"source": "reference", "grid": 50}` shows it with canvas
   coordinates; `region` zooms (up to 8x). `draw_info {"palette": 8, "samples": [[x,y],..]}`
   and `draw_color {"action": "pick", "source": "reference", "x", "y", "radius"}` read exact colors.
3. **Draw.** Layers, strokes, shapes, fills, selections and the rest, in canvas pixels.
4. **Preview.** `draw_view` (the drawing), `grid` for numbered gridlines, `region` to zoom.
5. **Compare.** `draw_view {"source": "side_by_side" | "overlay" | "diff"}` (or
   `"metrics": true` on any view) adds `compare`: `similarity` 0-100 (an estimate, half
   color difference and half edge difference, edges softened so a 1 px offset is not a
   miss), an 8x8 grid of per-tile similarity, and `worst_areas`: canvas rectangles with
   both average colors and a hint (too light, too dark, too much red, shape differs).
   The score is computed at most 640 px on the long side and only where the reference
   exists. `"image": false` returns the text alone.
6. **Refine.** Zoom into a worst area with `region`, fix it, compare again;
   `draw_edit undo` takes a step back.

`reference_clear` and `reference_info` complete the set. The reference is kept at most
4096 px on the long side (2048 on Android), flattened onto white, as RGB.

## File access

MCP file arguments (`path`) may only name files inside the drawings folder, a file the
person picked on screen this session, or a folder listed in `RUSTUDIO_DRAW_ROOTS`
(desktop; platform path separator). A relative path means inside the drawings folder.
Refused: `..`, NUL, links that lead out of those places, extensions other than
`.png`, `.jpg`, `.jpeg`, `.rsd`, files over 64 MB, base64 `data` over 64 MB. Reads check
the size before loading; writes go through a temporary file and a rename. Pass `data`
(base64) to hand over bytes without a file.

## Autosave

On when the workspace launcher is on (Android; `RUSTUDIO_WORKSPACES=1` elsewhere). Files
are in `<drawings>/autosave/`: `current.rsd`, `reference.png`, `meta.json`, and
`previous.rsd` (what a `new` or `open` replaced, if it had anything on it).

- Saves after 2.5 s without changes, one layer per frame (fast PNG, no pixel copy), and
  starts over if the picture changes meanwhile. Leaving the Drawing workspace, replacing
  the drawing, and quitting save at once.
- Loads lazily, the first time a `draw_*` tool or the screen needs it, so Roblox Studio
  never pays for it. A damaged autosave is set aside as `current.corrupt.rsd`.
- Frames drive it: if the app is in the background and an agent keeps drawing, the
  changes are written when frames resume or when the workspace is left.
- `draw_info.autosave` reports `enabled`, `saved`, `error`, `previous_drawing`.

## Memory on Android

Canvas: at most 8.4 million pixels (16.7 million elsewhere). All layers together: 480 MB
(1.2 GB). Undo history: 96 MB (256 MB). Imported pictures: 25 million pixels (50 million).
`draw_view` composites in bands of source rows and shrinks as it goes, so viewing a big
canvas never needs a full-size scratch copy.

## Not included

Text tool, rulers/perspective guides, comic frames and screen tones, 3D, a color-wheel
history, time-lapse, cloud/community features, and the system file picker (files are saved
to and opened from the drawings folder; `draw_canvas open/save` take paths inside the allowed folders, see "File access").
Brush names follow common categories; none of Ibis Paint's own brushes or assets are used.
