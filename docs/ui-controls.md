# UI graphics and controls (Canvas)

Unity's **Add Component › UI** tab. Every component is its own WASM
plugin in `plugins/` with a `"Компонент/UI"` entry and an Inspector
section role `<kind>_section`:

| Component | Plugin | Kind |
| --- | --- | --- |
| Image | `ui_image` | `image` |
| Raw Image | `ui_raw_image` | `raw_image` |
| Text (legacy UI) | `ui_text` | `text` |
| Mask | `ui_mask` | `mask` |
| Rect Mask 2D | `ui_rect_mask_2d` | `rect_mask_2d` |
| Outline | `ui_outline` | `outline` |
| Shadow | `ui_shadow` | `shadow` |
| Position As UV1 | `ui_position_as_uv1` | `position_as_uv1` |
| Selectable | `ui_selectable` | `selectable` |
| Button | `ui_button` | `button` |
| Toggle | `ui_toggle` | `toggle` |
| Toggle Group | `ui_toggle_group` | `toggle_group` |
| Slider | `ui_slider` | `slider` |
| Scrollbar | `ui_scrollbar` | `scrollbar` |
| Scroll Rect | `ui_scroll_rect` | `scroll_rect` |
| Dropdown | `ui_dropdown` | `dropdown` |
| Input Field | `ui_input_field` | `input_field` |

They are `UiComponentKind`s next to the layout components
([ui-layout.md](ui-layout.md)) and use the same commands:
`project_session.<kind>` (section context, which for these kinds also
lists `objects`, project `images` and the scripts' two-parameter
`functions` per object), `set_ui_component`, `add_ui_component` and
`remove_ui_component`. The settings, with their JSON fields, are in
`axiom_game::ui_widgets`; `set_ui_component`'s description lists them
for agents. An object has at most one graphic (Image, Raw Image or Text)
and one control (Selectable, Button, Toggle, Slider, Scrollbar,
Dropdown or Input Field). Object references (a control's target
graphic, a Slider's fill and handle, a Scroll Rect's content, …) are
object ids or null and are remapped when objects are duplicated or
pasted.

## Drawing

`axiom_game::ui_canvas::CanvasPainter` draws the canvases from the
laid-out rectangles: screen-space canvases on the renderer's screen layer
after post-processing (in Canvas sort order, then hierarchy order), and
world-space canvases as unlit sprites on the canvas object's plane. The
standalone game and the editor's Game view use it; the Game view shows
the authored UI while stopped too (with fills and handles placed, as in
Unity's edit mode).

- **Image**: simple (preserve aspect), 9-sliced (border in image pixels,
  pixels per unit), tiled and filled (horizontal, vertical, radial 360,
  reverse). PNG and JPEG images from the asset folder.
- **Raw Image**: the whole texture with a UV rectangle.
- **Text**: the editor's built-in font, size in canvas units, 9-way
  alignment, line spacing, word wrap or overflow, truncation and best fit.
- **Shadow / Outline**: copies of the object's graphic, offset by the
  effect distance (Outline: four copies), under it.
- **Mask / Rect Mask 2D**: children are drawn and hit only inside the
  object's rectangle (Rect Mask 2D minus its padding). Mask hides its own
  graphic when **Показывать** is off.
- Canvas Group alpha multiplies every graphic of its branch.

## Interaction

With an Event System and a Graphic Raycaster on the canvas (both are
created with **Добавить объект → UI → Canvas**), controls follow the
pointer: highlighted, pressed and selected states tint the target graphic
(colour tint transition), non-interactable controls (or Canvas Groups)
use the disabled colour. Button clicks, Toggle switches (with Toggle
Groups as radio buttons), Slider and Scrollbar drags and presses, Scroll
Rect drags and the mouse wheel (elastic, clamped or unrestricted
movement, inertia, linked scrollbars), Dropdown lists (drawn over the UI;
a click outside closes them) and Input Fields work in the game and in the
editor's Play mode. A click on an Input Field starts typing: the host
sends typed text, Backspace and Enter to `Game::type_text` (the desktop
game from window key events, the editor from the Game view's text
events) and keeps them from the game's controls while `Game::typing()`.
Content types limit the characters (integer, decimal, alphanumeric, PIN)
and Password and PIN show asterisks.

Controls call script functions (Unity's UnityEvents): every entry of
`on_click`, `on_value_changed` or `on_end_edit` names a function and the
object whose script has it (null: the control's object). The function
gets `(ctx, value)`: the Button's id, the Toggle's `true`/`false`, the
Slider's or Scrollbar's number, the Scroll Rect's vertical position, the
Dropdown's option index or the Input Field's text. A script on an object
with a Text reads and sets `ctx.text`; a script on a control reads and
sets `ctx.value` (see [scripting.md](scripting.md)). Runtime values start
from the authored ones and return to them on reset.

## Limits

- One built-in font; no rich text, font assets or font styles.
- Masks clip to rectangles (no alpha-shaped masks); Rect Mask 2D
  softness is stored but edges are hard. Masks act on screen-space
  canvases only.
- Position As UV1 is stored for compatibility; the built-in UI shading
  has no second UV channel to use.
- Transitions are colour tint or none (no sprite swap or animation) and
  change instantly.
- Input Fields have no caret movement, selection or clipboard; text is
  appended and erased from the end.
- No keyboard or gamepad navigation between controls.
- Dropdown lists use a fixed look instead of a template object.
