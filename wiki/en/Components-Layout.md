<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Макет]] · **English**

Components from **Add Component › Layout**. The values in the tables are those a component has when it is added.

They work only on objects inside a canvas: **Add Object › UI › Canvas**.

## Aspect Ratio Fitter

Keeps the ratio of width to height (Ratio = width / height, 16:9 ≈ 1.78). “Width › height” takes the height from the width; “Height › width” the other way round; “Fit in parent” is the largest rectangle inside the parent; “Envelope parent” the smallest one that covers it (the rest goes past the edges).

| Field | What it is | At first |
| --- | --- | --- |
| Mode | choice: None, Width › height, Height › width, Fit in parent, Envelope parent | None |
| Ratio | number | 1 |

## Canvas

The root of the interface: children with a Rect Transform are laid out in its rectangle. “Over the screen” takes the whole game screen (the outlines are seen in the Game window). Order: which canvas is on top when they overlap and when they are clicked. Pixels: round edges to pixels. A Graphic Raycaster on the canvas catches clicks. Images, text and buttons are in the Interface group; the canvas is drawn in the Game window and in the game.

| Field | What it is | At first |
| --- | --- | --- |
| Result | shown | 1920x1080 at 1920x1080 |
| Mode | choice: Over the screen, Screen (camera), In the world | Over the screen |
| Order | number | 0 |
| Pixels | checkbox | off |

## Canvas Group

Affects the object and all its children. Interactable: switch it off and the controls of the branch get no clicks or selection. Catches rays: switch it off and the canvas lets the branch through (clicks go to what is under it). Ignore groups above: do not multiply by the groups above. Alpha multiplies down the branch and makes its graphics (images and text) transparent.

| Field | What it is | At first |
| --- | --- | --- |
| Alpha | number from 0 to 1 | 1 |
| Interactable | checkbox | on |
| Catches rays | checkbox | on |
| Ignore groups above | checkbox | off |

## Canvas Scaler

How many screen pixels one canvas unit takes. “Constant pixels”: a unit = a pixel × Scale. “Scale with screen”: the interface is drawn for the Reference and stretched; Side balance 0 is by width, 1 by height; “Expand” shows the whole canvas, “Shrink” fills the screen. “Physical size”: units in cm, mm, inches or points at the screen's DPI (taken from the field). Needs a Canvas on the same object.

| Field | What it is | At first |
| --- | --- | --- |
| Result | shown | 1920x1080 at 1920x1080 |
| Mode | choice: Constant pixels, Scale with screen, Physical size | Constant pixels |
| Scale | number from 0.01 to 10 | 1 |

## Content Size Fitter

Fits the object to its content: to the min. or preferred size of its group (a Horizontal, Vertical or Grid Layout Group on the same object), or of its Layout Element when it has no group. “None”: the Rect Transform sets the size. Handy for lists that grow with the number of children.

| Field | What it is | At first |
| --- | --- | --- |
| Width | choice: None, Min. size, Preferred size | None |
| Height | choice: None, Min. size, Preferred size | None |

## Grid Layout Group

Puts children with a Rect Transform into a grid of equal cells of the Cell size. Start: the corner of the first cell; Order: fill rows or columns. Grid “Flexible”: as many as fit the width; “Columns” / “Rows”: exactly Count. Alignment: where the grid is when it is smaller than the object's rectangle.

| Field | What it is | At first |
| --- | --- | --- |
| Padding | vector of 4 | 0, 0, 0, 0 |
| Cell | vector of 2 | 100, 100 |
| Spacing | vector of 2 | 0, 0 |
| Start | choice: Upper left, Upper right, Lower left, Lower right | Upper left |
| Order | choice: By rows, By columns | By rows |
| Alignment | choice: Upper left, Upper center, Upper right, Left, Center, Right, Lower left, Lower center, Lower right | Upper left |
| Grid | choice: Flexible, Columns, Rows | Flexible |

## Horizontal Layout Group

Puts children with a Rect Transform in a row from left to right (except disabled ones and those with “Ignore layout” in their Layout Element). Padding: left, right, top, bottom; Spacing: between children; Reverse: from the end. Sizes: the group sets the children's width/height by their Layout Element (min., preferred, flexible); otherwise children keep their own. Scale: count the children's scale. Stretch: share the free room between children. The group then sets the children's positions.

| Field | What it is | At first |
| --- | --- | --- |
| Padding | vector of 4 | 0, 0, 0, 0 |
| Spacing | number | 0 |
| Alignment | choice: Upper left, Upper center, Upper right, Left, Center, Right, Lower left, Lower center, Lower right | Upper left |
| Reverse | checkbox | off |
| Sizes: Width | checkbox | off |
| Sizes: Height | checkbox | off |
| Scale: Width | checkbox | off |
| Scale: Height | checkbox | off |
| Stretch: Width | checkbox | on |
| Stretch: Height | checkbox | on |

## Layout Element

What the object asks of its parent's group (the checkbox turns a value on). Min. width and height: never smaller; Preferred: this much when there is room; Flexible: a share of the remaining room compared with its neighbors (0 does not grow). Without values the group takes the size from the Rect Transform. Ignore layout: the group leaves the object alone and it stands by its own Rect Transform.

| Field | What it is | At first |
| --- | --- | --- |
| Ignore layout | checkbox | off |
| Min. width | checkbox | off |
| Min. width | number | 0 |
| Min. height | checkbox | off |
| Min. height | number | 0 |
| Preferred width | checkbox | off |
| Preferred width | number | 0 |
| Preferred height | checkbox | off |
| Preferred height | number | 0 |
| Flexible width | checkbox | off |
| Flexible width | number | 0 |
| Flexible height | checkbox | off |
| Flexible height | number | 0 |

## Rect Transform

The rectangle of an interface object inside its parent's rectangle (y goes up). Anchors are shares of the parent (0…1) that the object's corners hold to: at one point the object keeps its size, apart it stretches with the parent and Size delta is added to the stretched size. Position is the offset of the pivot from the anchors; Pivot is the point of the object (0…1) that rotation and scale go around. A preset sets the anchors and the pivot and presses the object to them. A script reads the result in ctx.rect ([x, y, w, h] in screen pixels).

| Field | What it is | At first |
| --- | --- | --- |
| Anchors | choice: Center, Upper left, Top, Upper right, Left, Right, Lower left, Bottom, Lower right, Width, Height, Stretch | Center |
| Position | vector of 2 | 0, 0 |
| Size | vector of 2 | 100, 100 |
| Anchor, min. | vector of 2 | 0.5, 0.5 |
| Anchor, max. | vector of 2 | 0.5, 0.5 |
| Pivot | vector of 2 | 0.5, 0.5 |
| Rotation | number | 0 |
| Scale | vector of 2 | 1, 1 |

## Vertical Layout Group

Puts children with a Rect Transform in a column from top to bottom (except disabled ones and those with “Ignore layout” in their Layout Element). Padding: left, right, top, bottom; Spacing: between children; Reverse: from the end. Sizes: the group sets the children's width/height by their Layout Element (min., preferred, flexible); otherwise children keep their own. Scale: count the children's scale. Stretch: share the free room between children. The group then sets the children's positions.

| Field | What it is | At first |
| --- | --- | --- |
| Padding | vector of 4 | 0, 0, 0, 0 |
| Spacing | number | 0 |
| Alignment | choice: Upper left, Upper center, Upper right, Left, Center, Right, Lower left, Lower center, Lower right | Upper left |
| Reverse | checkbox | off |
| Sizes: Width | checkbox | off |
| Sizes: Height | checkbox | off |
| Scale: Width | checkbox | off |
| Scale: Height | checkbox | off |
| Stretch: Width | checkbox | on |
| Stretch: Height | checkbox | on |
