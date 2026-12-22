// Охранник виллы: обход, поиск на шум, стрельба очередями.
fn fields() { #{ post: vec3(0.0, 0.0, 0.0), hp: 100, sight: 20.0 } }

fn start(ctx) {
    ctx.state.hp = ctx.fields.hp;
    ctx.state.dead = false;
    ctx.state.mode = "patrol";
    ctx.state.home = ctx.position;
    ctx.state.to_post = true;
    ctx.state.sees = false;
    ctx.state.seen_at = -100.0;
    ctx.state.fire_at = 0.0;
    ctx.state.burst = 0;
    ctx.state.wait = 0.0;
    ctx.state.heard_at = 0.0;
    ctx.state.deaf_until = 0.0;
    ctx.state.clip = "";
    ctx.state.player = ctx.find("Player");
    ctx.state.visual = ctx.child("Visual");
    ctx.state.flash = ctx.child("Flash");
    ctx.state.model = ctx.child("Soldier");
    ctx.state.flash.visible = false;
    ctx.every(0.15, "think");
    play(ctx, "Guard");
}

fn play(ctx, clip) {
    if ctx.state.clip != clip {
        ctx.state.clip = clip;
        ctx.state.model.play_animation(clip, 0.15);
    }
}

fn think(ctx) {
    if ctx.state.dead || (ctx.globals.over ?? false) { return; }
    let camera = ctx.state.player.child("Camera");
    let eyes = ctx.position + vec3(0, 0.7, 0);      // точка объекта — центр капсулы
    let to = camera.position - vec3(0, 0.08, 0) - eyes;
    let front = ctx.state.visual.forward;
    let sees = false;
    if to.length < ctx.fields.sight && (ctx.state.mode == "fight" || angle(front, to) < 70.0) {
        let hit = ctx.raycast(eyes, to.normalized, to.length + 0.5, #{ triggers: false });
        sees = hit != () && hit.id == ctx.state.player;
    }
    if sees {
        if ctx.state.mode != "fight" { ctx.state.fire_at = ctx.time + reaction(ctx); }
        ctx.state.mode = "fight";
        ctx.state.seen_at = ctx.time;
        ctx.state.last = ctx.state.player.position;
    } else if ctx.state.mode == "fight" && ctx.time - ctx.state.seen_at > 0.8 {
        search(ctx, ctx.state.last);
    }
    ctx.state.sees = sees;
}

fn reaction(ctx) { if (ctx.globals.level ?? 1) == 2 { 0.3 } else { 0.65 } }

fn search(ctx, at) {
    ctx.state.mode = "search";
    ctx.state.until_time = ctx.time + 9.0;
    ctx.go_to(at);
}

fn on_noise(ctx, at) {
    if ctx.state.dead || ctx.state.mode == "fight" { return; }
    // Путь ищется долго: охранники откликаются вразнобой и не на каждый выстрел.
    if ctx.time < ctx.state.deaf_until || ctx.distance_to(at) > 20.0 { return; }
    ctx.state.deaf_until = ctx.time + 2.0;
    ctx.state.heard_at = ctx.time + random(0.1, 1.0);
    ctx.state.heard = at;
}

fn update(ctx) {
    if ctx.dt == 0.0 || ctx.state.dead { return; }
    if ctx.globals.over ?? false { ctx.stop(); play(ctx, "Guard"); return; }
    if ctx.state.heard_at > 0.0 && ctx.time >= ctx.state.heard_at {
        ctx.state.heard_at = 0.0;
        if ctx.state.mode != "fight" { search(ctx, ctx.state.heard); }
    }
    let visual = ctx.state.visual;
    if ctx.state.mode == "fight" {
        ctx.stop();
        let at = ctx.state.last;
        let way = (at - ctx.position).flat;
        if way.length > 0.1 { visual.orientation = move_towards(visual.orientation, look_rotation(way), 360.0 * ctx.dt); }
        play(ctx, "Guard");
        if ctx.state.sees && ctx.time >= ctx.state.fire_at { shoot(ctx); }
        return;
    }
    visual.local_rotation = move_towards(visual.local_rotation, vec3(0, 0, 0), 360.0 * ctx.dt);
    if ctx.state.mode == "search" {
        if ctx.time > ctx.state.until_time { ctx.state.mode = "patrol"; }
    } else if ctx.time > ctx.state.wait && !ctx.has_path {
        ctx.go_to(if ctx.state.to_post { ctx.fields.post } else { ctx.state.home });
        ctx.state.to_post = !ctx.state.to_post;
        ctx.state.wait = ctx.time + random(3.0, 6.0);
    }
    play(ctx, if ctx.agent_speed > 0.3 { "Patrol" } else { "Guard" });
}

fn shoot(ctx) {
    ctx.state.burst += 1;
    if ctx.state.burst >= 3 {
        ctx.state.burst = 0;
        ctx.state.fire_at = ctx.time + random(0.8, 1.4);
    } else {
        ctx.state.fire_at = ctx.time + 0.13;
    }
    ctx.play_one_shot(0.8);
    ctx.state.flash.visible = true;
    ctx.after(0.05, "flash_off");
    let far = ctx.distance_to(ctx.state.player);
    let chance = clamp(0.75 - far * 0.022, 0.15, 0.7);
    if (ctx.globals.level ?? 1) == 2 { chance += 0.15; }
    if random() < chance { ctx.state.player.send("on_shot", random_int(6, 11)); }
}

fn flash_off(ctx) { ctx.state.flash.visible = false; }

fn on_hit(ctx, info) {
    if ctx.state.dead { return; }
    let damage = info.damage;
    if info.y - ctx.y > 0.6 { damage *= 3; }
    ctx.state.hp -= damage;
    if ctx.state.hp > 0 {
        if ctx.state.mode != "fight" { search(ctx, info.by.position); }
        return;
    }
    ctx.state.dead = true;
    ctx.cancel("think");
    ctx.stop();
    ctx.trigger = true;
    ctx.state.flash.visible = false;
    play(ctx, "Fall");
    ctx.broadcast("on_kill");
    ctx.destroy(20.0);
}
