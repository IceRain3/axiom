// Objective logic is ordinary script code, not a Game Rules record.
fn update(ctx) {
    let p = position_of(ctx.nodes, 1);
    if ctx.globals.score >= 3 && p.len() == 3 {
        let dx = p[0] - ctx.x;
        let dy = p[1] - ctx.y;
        let dz = p[2] - ctx.z;
        if dx*dx + dy*dy + dz*dz <= 0.85 * 0.85 {
            ctx.globals.won = true;
            ctx.globals.status = "Victory!";
        }
    }
    ctx
}
