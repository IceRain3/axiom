[[Русский|Скрипты-вместе]] · **English**

There are three ways to do something with another script. How to get an object's id: [[Objects from Scripts|Objects-from-Scripts]].

## Take its data (GetComponent)

```rust
fn update(ctx) {
    let player = ctx.find("Player");
    if player == -1 { return; }
    let health = player.component("Health");      // (): no such script
    if health != () && (health.hp ?? 100) <= 0 {
        ctx.globals.status = "The player is dead";
    }
}
```

`health.hp` is what that script keeps in `ctx.state.hp`, or, if it is not there, its Inspector field. Writing works the same way: `health.hp = 5`. In full: `health.state`, `health.fields`, `health.enabled`.

Put the component in a variable first: the language does not allow the line `player.component("Health").hp = 5`.

## Call its function

```rust
// Scripts/Health.rhai
fn fields() { #{ hp: 10 } }

fn awake(ctx) { ctx.state.hp = ctx.fields.hp; }

fn hit(ctx, damage) {
    ctx.state.hp -= damage;
    if ctx.state.hp <= 0 { ctx.destroy(); }
    ctx.state.hp                                  // the answer for the caller
}
```

```rust
// Scripts/Bullet.rhai
fn on_enter(ctx, other) {
    if other.has_script("Health") {
        let left = other.invoke("hit", 5);        // runs right now
        print("left: " + left);
    }
    ctx.destroy();
}
```

A function called from outside has one or two parameters: `ctx` and a value. To pass more, pass a map: `#{ damage: 5, from: ctx.id }`.

## Send a message (SendMessage)

```rust
fn on_enter(ctx, other) {
    other.send("on_hit", 5);                      // to the scripts of one object
    ctx.broadcast("on_alarm");                    // to every script of the scene
}

fn on_hit(ctx, damage) { print("hit " + damage); }
fn on_alarm(ctx) { print("alarm"); }
```

A message arrives a little later, at step 6 of a tick. If nobody has such a function, nothing happens. With `invoke` that would be an error.

## Singleton

A script on one object that runs the common business. It needs no special trick:

```rust
// Scripts/GameManager.rhai
fn awake(ctx) { ctx.state.score = 0; }

fn on_score(ctx, points) {
    ctx.state.score += points;
    ctx.globals.status = "Score: " + ctx.state.score;
}
```

From any other script:

```rust
fn on_enter(ctx, other) {
    ctx.send(ctx.find_script("GameManager"), "on_score", 10);
}
```

## Libraries and «classes»

Common functions go into a file of their own and are joined with `fn uses()`:

```rust
// Lib/Unit.rhai
fn unit_new(hp) { #{ hp: hp, hit: Fn("unit_hit") } }
fn unit_hit(damage) { this.hp -= damage; }
```

An heir takes what is there and changes a part:

```rust
// Lib/Boss.rhai
fn uses() { ["Lib/Unit"] }
fn boss_new(hp) {
    let boss = unit_new(hp * 2);
    boss.hit = Fn("boss_hit");
    boss
}
fn boss_hit(damage) { this.hp -= damage / 2; }
```

```rust
// Scripts/Arena.rhai
fn uses() { ["Lib/Boss"] }
fn start(ctx) {
    let boss = boss_new(10);
    boss.hit(4);
    print(boss.hp);     // 18: the boss's armour halves the damage
    ctx.state.boss = boss;
}
```

`this` inside a function is whoever it was called on. If the script and a library have functions of the same name, the script wins. Up to 16 libraries can be joined, nested up to 4 deep.
