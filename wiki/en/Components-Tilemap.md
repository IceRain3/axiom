<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Карта-плиток]] · **English**

Components from **Add Component › Tilemap**. The values in the tables are those a component has when it is added.

## Tilemap

A flat map of tiles in the cells of a grid (the parent's Grid; without one, 1×1 m cells in the XY plane). Add tiles to the palette (a whole image or a cell of a sheet: columns × rows and a number), choose a brush and paint in the Scene window: “Paint” places the chosen tile with clicks and drags, “Erase” removes tiles; one stroke is undone with one Ctrl+Z. It is seen with a Tilemap Renderer (added together).

| Field | What it is | At first |
| --- | --- | --- |
| Grid | shown | none: 1×1 cells |
| Brush | choice: Off, Paint, Erase | Off |
| Cells | shown | 0 |
| Color | colour | 1, 1, 1, 1 |
| Anchor | vector of 2 | 0.5, 0.5 |

## Tilemap Renderer

Draws this object's tilemap (without light or shadows). Order: which maps are on top; a larger number is drawn over a smaller one. Mask: show it only inside or outside a sprite mask. “In batches” draws the map in a few large batches, “One by one” tile after tile (they look the same).

| Field | What it is | At first |
| --- | --- | --- |
| Mode | choice: In batches, One by one | In batches |
| Order | number | 0 |
| Mask | choice: None, Inside the mask, Outside the mask | None |
