# UI layout

`axiom_game::ui` lays out Unity-style UI rectangles; Canvas UI is not drawn yet (Image, Text and other graphics come with the UI components). The layout already drives pointer events, scripts and the editor's outlines. UI Toolkit documents (the UI Document component) are drawn: see [media.md](media.md).

## Components

Stored in the project as `ui` (`UiComponents`), one map per kind, keyed by object id:

| Kind | Settings |
| --- | --- |
| `rect_transform` | `anchor_min`, `anchor_max` (0…1 of the parent, y up, min ≤ max), `pivot`, `anchored_position`, `size_delta`, `rotation` (degrees), `scale` |
| `canvas` | `render_mode` (`screen_space_overlay`, `screen_space_camera`, `world_space`), `sort_order`, `pixel_perfect` |
| `canvas_scaler` | `mode` (`constant_pixel_size`, `scale_with_screen_size`, `constant_physical_size`), `scale_factor`, `reference_resolution`, `screen_match` (`match_width_or_height`, `expand`, `shrink`), `match_width_or_height`, `physical_unit`, `fallback_dpi`; needs a Canvas on the same object |
| `canvas_group` | `alpha`, `interactable`, `blocks_raycasts`, `ignore_parent_groups` |
| `horizontal_layout_group`, `vertical_layout_group` | `padding` [left, right, top, bottom], `spacing`, `child_alignment`, `reverse_arrangement`, `control_child_size`, `use_child_scale`, `child_force_expand` ([width, height] each) |
| `grid_layout_group` | `padding`, `cell_size`, `spacing`, `start_corner`, `start_axis`, `child_alignment`, `constraint` (`flexible`, `fixed_column_count`, `fixed_row_count`), `constraint_count` |
| `layout_element` | `ignore_layout`, `min_width`, `min_height`, `preferred_width`, `preferred_height`, `flexible_width`, `flexible_height` (each a number or `null`) |
| `content_size_fitter` | `horizontal`, `vertical` (`unconstrained`, `min_size`, `preferred_size`) |
| `aspect_ratio_fitter` | `mode` (`none`, `width_controls_height`, `height_controls_width`, `fit_in_parent`, `envelope_parent`), `ratio` (width / height) |

An object has at most one layout group. Validation refuses unknown objects, a scaler without its canvas, unordered anchors and out-of-range values.

## Layout

`ui::layout(components, nodes, screen)` returns a `UiLayout`: every canvas with its scale (canvas units → pixels) and size, and a `UiRect` per live object under a canvas (size, corners in canvas space, corners in screen pixels for screen-space canvases, the Canvas Group alpha / interactable / blocks-raycasts product and a drawing depth). It follows Unity's two passes: sizes bottom-up (min / preferred / flexible from Layout Elements, groups and fitters), then rectangles top-down (anchors, groups placing and sizing children, fitters). Objects under a canvas without a Rect Transform behave as the default one (100×100 at the parent's centre). Inactive (destroyed) objects are skipped.

The game lays its UI out every fixed step for the current screen (the Game view's or the player window's pixel size) before events run; `Game::ui_layout()` returns it. A Graphic Raycaster on a canvas hits these rectangles (screen-space canvases directly, world-space canvases by the pointer ray against the canvas plane), topmost first by sort order and depth; the object hit, or its nearest ancestor with an event handler, gets the pointer events. Scripts read `ctx.screen` and `ctx.rect` ([scripting.md](scripting.md)).

## Not yet

- No Canvas UI drawing: Canvas Group alpha, Pixel Perfect and sort order only affect hit order until graphics exist.
- Screen Space – Camera is laid out like Overlay.
- A canvas nested in another canvas is laid out as part of the root canvas.
- A Rect Transform does not move the object's 3D Transform; on a world-space canvas the canvas object's Transform places the plane (scale it down, e.g. 0.01), while children are positioned by layout only for hits and scripts.
