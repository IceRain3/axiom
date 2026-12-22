<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Ввод]] · **English**

Components from **Add Component › Input**. The values in the tables are those a component has when it is added.

## Player Input

The object is one player (up to four per scene). Its script reads only its own device in ctx.input, ctx.pressed, ctx.released: the keyboard with the mouse or its gamepad. Also ctx.player (a number from 0), ctx.joined and ctx.device. “Send Messages” calls fn on_&lt;action>(ctx, value) when an action is pressed, released or changes, on_jump for example; “Broadcast Messages” calls the children's too. Without a Player Input Manager players play at once: “Any” takes every device, “Gamepad” the next free one. With a manager they wait to join.

| Field | What it is | At first |
| --- | --- | --- |
| Player | shown | 1 of 1 |
| Device | choice: Any, Keyboard and mouse, Gamepad | Any |
| Behavior | choice: Send Messages, Broadcast Messages, Only ctx.input | Send Messages |

## Player Input Manager

The scene has no objects with a Player Input: add it to the players' objects (Add Component › Input).

One per scene. Players are objects with a Player Input: until a device joins they wait (ctx.joined = false, no input). A free device (the keyboard or a gamepad nobody has) presses any button or the “Join action” and becomes the next player. This object's script gets fn on_player_joined(ctx, player) and on_player_left(ctx, player) (player.index, player.id, player.device); “By hand”: a script sets ctx.join_player = the device's number (0 the keyboard, 1–4 gamepads). “Open”: new players may join; “Leaving”: a player leaves when its gamepad is unplugged. Player objects are not created from a prefab but taken from the scene; there is no split screen yet.

| Field | What it is | At first |
| --- | --- | --- |
| Joining | choice: Any button, Join action, By hand (script) | Any button |
| Max. players | number | 4 |
| Open | checkbox | on |
| Leaving | checkbox | on |
