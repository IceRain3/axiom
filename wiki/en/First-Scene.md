[[Русский|Первая-сцена]] · **English**

We will make a ball that rolls, jumps and collects coins.

## 1. The project

**File › New Project…**, choose a place and a name. A folder appears with `assets/` inside and the scene `Scenes/Main.ascene`, which already has a camera and a light.

## 2. The floor and the player

1. Right-click in the Hierarchy › **Add Object › Plane**. Name it `Floor`. In the Inspector **Add Component › Physics › Box Collider**.
2. In the same way add a **Sphere**, name it `Player`, raise it by 1 along Y. Add **Physics › Sphere Collider** and **Physics › Rigidbody**.

A collider is the shape things hit. A Rigidbody means «physics controls this object»: it falls and bounces. The floor does not need one, or it would fall too.

## 3. The player's script

On `Player`: **Add Component › New Script…**, name it `Player`. Replace the code:

```rust
// Scripts/Player.rhai
fn fields() {
    #{
        speed: 5.0,
        jump: 5.0,
    }
}

fn update(ctx) {
    ctx.vx = ctx.input_x * ctx.fields.speed;
    ctx.vz = ctx.input_z * ctx.fields.speed;
    if ctx.pressed.jump && ctx.touching.len() > 0 {
        ctx.vy = ctx.fields.jump;
    }
}
```

What happens here:

- `fields()` shows the numbers in the Inspector. They can be changed without touching the code.
- `update` is called 60 times a second. It gets `ctx`, the object itself and everything around it, and changes it.
- `input_x` and `input_z` are WASD or the left stick, from −1 to 1.
- `ctx.touching` is who the object touches now. An empty list means the ball is in the air and must not jump.

Press **Ctrl+P**. To stop, **Ctrl+P** again.

## 4. A coin

Add a **Cylinder**, name it `Coin`, put it near the player. Give it a **Box Collider** and switch on **Trigger** in it: a trigger does not push, it only tells about the contact. Then a new script `Coin`:

```rust
// Scripts/Coin.rhai
fn on_trigger_enter(ctx, other) {
    if other == ctx.find("Player") {
        ctx.globals.coins = (ctx.globals.coins ?? 0) + 1;
        print("Coins: " + ctx.globals.coins);
        ctx.destroy = true;
    }
}

fn update(ctx) {
    ctx.yaw += 90.0 * ctx.dt;
}
```

- `ctx.globals` is a common box for all scripts.
- `?? 0` means «if there is nothing yet, take 0».
- `print` writes to the **Console** tab.

Multiply the coins with **Ctrl+D**.

## 5. Saving

**Ctrl+S**. What changed while the game ran goes back when it stops, as in Unity.

Next: [[Script Basics|Script-Basics]], [[Objects from Scripts|Objects-from-Scripts]], [[Recipes]], [[Building a Game|Building-a-Game]].
