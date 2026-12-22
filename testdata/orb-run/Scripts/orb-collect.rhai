// One script file, independent instance on each orb.
fn update(ctx) {
    let p = position_of(ctx.nodes, 1);
    if p.len() == 3 {
        let dx = p[0] - ctx.x;
        let dy = p[1] - ctx.y;
        let dz = p[2] - ctx.z;
        if dx*dx + dy*dy + dz*dz <= 0.85 * 0.85 {
            ctx.globals.score += 1;
            ctx.globals.status = "Orbs: " + ctx.globals.score + "/3";
            ctx.play_sound = true;
            ctx.emit_particles = 40;
            ctx.destroy = true;
        }
    }
    ctx.yaw += 90.0 * ctx.dt;
    ctx
}
