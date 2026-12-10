// Player behavior; input and physics are supplied by AXIOM.
fn start(ctx) {
    ctx.globals.score = 0;
    ctx.globals.won = false;
    ctx.globals.status = "Collect all three orbs";
    ctx
}
fn update(ctx) {
    if ctx.globals.won {
        ctx.vx = 0.0;
        ctx.vz = 0.0;
    } else {
        ctx.vx = ctx.input_x * 5.0;
        ctx.vz = ctx.input_z * 5.0;
        // Jump (Space by default, see Project Settings) while touching
        // something, e.g. the floor.
        if (ctx.pressed.jump ?? false) && ctx.touching.len() > 0 {
            ctx.vy = 5.0;
        }
    }
    ctx
}
