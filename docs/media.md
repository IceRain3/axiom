# Tilemaps, video, timelines and UI Toolkit

Four Unity component groups that share the effect-component storage
(`EffectComponents` in `axiom_game::effects`, edited with `set_effect` /
`add_effect` / `remove_effect`) and are run by `axiom_game::media`
while the game plays. Each component is its own WASM plugin.

| Component | Plugin | Add Component | Settings key |
| --- | --- | --- | --- |
| Tilemap | `tilemap` | Tilemap | `tilemap` |
| Tilemap Renderer | `tilemap_renderer` | Tilemap | `tilemap_renderer` |
| Video Player | `video_player` | Видео | `video_player` |
| Playable Director | `playable_director` | Playables | `playable_director` |
| UI Document | `ui_document` | UI Toolkit | `ui_document` |

## Tilemap and Tilemap Renderer

A Tilemap keeps a palette (up to 256 tiles: a whole image, or one cell
of a tile sheet cut into columns × rows, with a tint) and the painted
cells `[x, y, tile]` (up to 65 536). Its cells are those of the parent
object's **Grid** (cell size, gap, layout, swizzle); without one, 1 × 1
cells in the object's XY plane. Tiles are drawn as unlit sprites by the
Tilemap Renderer (order in layer, Sprite Mask interaction); adding either
component adds the other, and removing the Tilemap removes its renderer.

Painting: **Рисовать** / **Стирать** in the section turn the Scene view's
tile brush on (`tilemap_brush {id, mode: paint|erase|off}`). With the
Tilemap's object selected, clicks and drags paint the palette tile marked
**Кисть** or erase; the cell under the pointer is outlined and a stroke
undoes as one step. Agents paint with `paint_tiles {id, cells, erase}`.

## Video Player

Plays `.avi` files with Motion-JPEG (or uncompressed 24-bit) video and
animated `.gif` files (`axiom_assets::video`). Other formats must be
converted first, for example
`ffmpeg -i in.mp4 -c:v mjpeg -q:v 3 -an out.avi`. AVI frames are read
from disk one at a time; GIFs are decoded whole when opened (up to
512 MB of frames). Sound inside a video is not played — use an Audio
Source.

Render modes: **На материал** (the object's mesh draws a copy whose base
colour texture is the video), **Дальний план** / **Передний план** (the
camera's far or near plane, with aspect stretch / fit inside / fit
outside and opacity) and **Только API** (time only, not drawn). Play on
awake, loop and speed (0–10) control the clock; scripts use
`ctx.play_video`, `ctx.pause_video`, `ctx.stop_video` and read
`ctx.video_time`, `ctx.video_length`, `ctx.video_playing`. In Edit mode
a mesh shows the first frame. A camera plane shows the video from play to
stop only: on pause and at the end the last frame stays, and with the
object switched off (or in Edit mode) there is none.

## Playable Director (Timeline)

The timeline is stored in the director's settings (Unity keeps it in a
separate asset): up to 32 tracks of up to 64 clips, each clip a start,
a duration and a name. Tracks:

- **Активация** — the bound object (and its children) is shown only
  during the track's clips while the timeline plays.
- **Анимация** — the bound object's Animator (or Animation) is posed with
  the named clip at the clip's local time.
- **Звук** — the bound object's Audio Source plays during each clip.
- **Сигнал** — at each marker the director object's scripts get
  `on_signal(ctx, name)`.

Wrap mode: **Держать** (stay on the last frame), **Повтор** (start over;
markers before the end fire first) or **Стоп** (stop and let go of the
bound objects). Scripts on the director's object use `ctx.play_timeline`,
`ctx.pause_timeline`, `ctx.stop_timeline` and read `ctx.timeline_time`,
`ctx.timeline_length`, `ctx.timeline_playing`. Timelines run only in
Play mode (no scrubbing in Edit mode yet).

## UI Document (UI Toolkit)

A `.uxml` document drawn over the game view, after post-processing (the
renderer's screen layer: `EffectFrame::screen`, `ScreenBatch`), in the
player and the editor's Game view. Text uses the bundled Ubuntu font
(Latin and Cyrillic) rasterized into a glyph atlas. **Создать документ**
writes `UI/Document.uxml` and `UI/Document.uss` (`create_ui_document`).

Supported UXML: `VisualElement` (and `ScrollView`, `GroupBox`, `Box`,
`Foldout` as plain boxes), `Label`, `Button`, `Image` (`src` or
`background-image`), `Toggle`, `ProgressBar`, `TextField` (shown, not
editable), with `name`, `class`, `style`, `text` / `label` / `title`,
`value`, `low-value`, `high-value`; `<Style src="…uss"/>` loads a sheet
next to the document. Other elements and their content are skipped.

Supported USS: selectors by type, `.class`, `#name`, `:hover`,
`:checked` and descendant chains (ordered by specificity); properties
`width`, `height`, `min-width`, `min-height`, `flex-direction`,
`flex-grow` / `flex`, `justify-content`, `align-items`, `align-self`,
`margin*`, `padding*`, `position: absolute` with `left` / `top` /
`right` / `bottom`, `background-color`, `background-image`,
`-unity-background-image-tint-color`, `color`, `font-size`,
`-unity-text-align`, `white-space`, `border-width`, `border-color`,
`border-radius` (not rounded when drawn), `opacity`, `display`,
`visibility`. Lengths are pixels or percentages; colours `#rgb`,
`#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()` and common names.

Scaling: **Пиксели** (a fixed multiplier) or **По экрану** (screen width
over the reference resolution's width). Documents with a higher sort
order draw on top. Scripts on the document's object get
`on_click(ctx, name)` for Buttons and Toggles and set
`ctx.ui_text`, `ctx.ui_show` and `ctx.ui_value` (see
[scripting.md](scripting.md)).

Limits: no text input, scrolling, transitions, rounded corners,
`flex-wrap`, `flex-shrink` or USS variables. Canvas (uGUI) graphics and
controls are a separate system ([ui-controls.md](ui-controls.md)).
