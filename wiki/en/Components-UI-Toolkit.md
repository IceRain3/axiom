<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Интерфейс-из-файла]] · **English**

Components from **Add Component › UI Toolkit**. The values in the tables are those a component has when it is added.

## UI Document

An interface from a .uxml file (UI Toolkit) with .uss styles over the Game window. Supported are the elements VisualElement, Label, Button, Image, Toggle, ProgressBar, TextField (shown only), selectors by type, .class, #name, :hover, :checked and the main properties (sizes, flex, margins, colors, font, borders, position: absolute). “Create Document” writes an example into the UI folder. This object's scripts: on_click(ctx, name) for buttons; ctx.ui_text = #{score: "10"}, ctx.ui_show = #{menu: false}, ctx.ui_value = #{health: 50}. Order: which document is on top.

| Field | What it is | At first |
| --- | --- | --- |
| Document | choice from a list | — none — |
| Reference | choice: 1280×720, 1920×1080, 2560×1440, 800×600, 1080×1920 | 1280×720 |
| Order | number | 0 |
| Scale | choice: Pixels, Scale with screen | Scale with screen |
