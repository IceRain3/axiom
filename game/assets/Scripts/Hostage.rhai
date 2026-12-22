// Заложник: ждёт на коленях, по команде идёт за бойцом к причалу.
fn start(ctx) {
    ctx.state.following = false;
    ctx.state.hp = 60;
    ctx.state.clip = "";
    ctx.state.model = ctx.child("Soldier");
    ctx.state.exit = ctx.find("Exit");
    play(ctx, "Kneel");
}

fn play(ctx, clip) {
    if ctx.state.clip != clip {
        ctx.state.clip = clip;
        ctx.state.model.play_animation(clip, 0.2);
    }
}

fn on_follow(ctx, who) {
    ctx.state.following = true;
    ctx.state.leader = who;
    ctx.state.next = 0.0;
}

fn update(ctx) {
    if !ctx.state.following || ctx.dt == 0.0 || ctx.state.hp <= 0 { return; }
    if ctx.distance_to(ctx.state.exit) < 4.5 {
        ctx.state.following = false;
        ctx.broadcast("on_rescued");
        ctx.active = false;
        return;
    }
    if ctx.time >= ctx.state.next {
        ctx.state.next = ctx.time + 0.4;
        if ctx.distance_to(ctx.state.leader) > 2.4 { ctx.go_to(ctx.state.leader.position); } else { ctx.stop(); }
    }
    play(ctx, if ctx.agent_speed > 0.3 { "Walk" } else { "Idle" });
}

fn on_hit(ctx, info) {
    if ctx.state.hp <= 0 { return; }
    ctx.state.hp -= info.damage;
    if ctx.state.hp <= 0 {
        ctx.stop();
        play(ctx, "Fall");
        ctx.broadcast("on_hostage_dead");
    }
}
