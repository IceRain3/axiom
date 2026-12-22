// Боец от первого лица: ходьба, стрельба, перезарядка, заложники.
fn fields() {
    #{ walk: 3.0, run: 5.2, mouse: 0.12, jump: 4.6, damage: 34, magazine: 30, reserve: 90 }
}

fn start(ctx) {
    let s = ctx.state;
    s.hp = 100;
    s.ammo = ctx.fields.magazine;
    s.reserve = ctx.fields.reserve;
    s.pitch = 0.0;
    s.up = 0.0;
    s.next = 0.0;
    s.kick = 0.0;
    s.steps = 0.0;
    s.reloading = false;
    s.speed = 0.0;
    s.clip = "";
    s.busy = 0.5;
    ctx.state = s;
    ctx.state.camera = ctx.child("Camera");
    ctx.state.arms = ctx.child("Arms");
    ctx.state.spark = ctx.child("Spark");
    ctx.state.spark.visible = false;
    ctx.state.busy = ctx.time + 0.5;
    ctx.state.flash = ctx.child("Muzzle");
    ctx.state.hurt = ctx.find("Hurt");
    ctx.state.hp_text = ctx.find("HpText");
    ctx.state.ammo_text = ctx.find("AmmoText");
    ctx.state.hint = ctx.find("HintText");
    ctx.state.flash.light_on = false;
    ctx.state.hurt.active = false;
    ctx.cursor_locked = true;
    arms(ctx, "ArmsDraw", 0.0);
    show(ctx);
}

fn show(ctx) {
    ctx.state.hp_text.text = "Здоровье " + ctx.state.hp;
    ctx.state.ammo_text.text = if ctx.state.reloading { "Перезарядка…" } else { `${ctx.state.ammo} / ${ctx.state.reserve}` };
}

fn update(ctx) {
    if ctx.dt == 0.0 || (ctx.globals.over ?? false) { return; }
    look(ctx);
    walk(ctx);
    // Действие, а не клавиша: свободную R плеер движка понимает как «начать сцену заново».
    if ctx.pressed.reload { reload(ctx); }
    if ctx.input.fire > 0.5 && ctx.time >= ctx.state.next && !ctx.state.reloading { shoot(ctx); }
    hostages(ctx);
    hands(ctx);
}

// Клип рук: стоит, идёт тихо или бежит; выстрел и перезарядка важнее.
fn hands(ctx) {
    if ctx.state.reloading || ctx.time < ctx.state.busy { return; }
    let speed = ctx.state.speed;
    arms(ctx, if speed < 0.3 { "ArmsIdle" } else if speed < 4.0 { "ArmsWalk" } else { "ArmsRun" }, 0.18);
}

fn arms(ctx, clip, fade) {
    if ctx.state.clip == clip { return; }
    ctx.state.clip = clip;
    ctx.state.arms.play_animation(clip, fade);
}

fn look(ctx) {
    ctx.yaw -= ctx.mouse_dx * ctx.fields.mouse;
    ctx.state.pitch = clamp(ctx.state.pitch - ctx.mouse_dy * ctx.fields.mouse, -85.0, 85.0);
    ctx.state.kick = move_towards(ctx.state.kick, 0.0, 14.0 * ctx.dt);
    let camera = ctx.state.camera;
    camera.local_rotation = vec3(ctx.state.pitch + ctx.state.kick, 0, 0);
    let low = ctx.key("Ctrl");
    camera.local_position = move_towards(camera.local_position, vec3(0, if low { 0.05 } else { 0.7 }, 0), 4.0 * ctx.dt);
}

fn walk(ctx) {
    let camera = ctx.state.camera;
    let slow = ctx.key("Shift") || ctx.key("Ctrl");
    let speed = if slow { ctx.fields.walk } else { ctx.fields.run };
    let way = clamp_length(camera.right * ctx.input_x - camera.forward.flat.normalized * ctx.input_z, 1.0) * speed;
    if ctx.is_grounded {
        ctx.state.up = if ctx.pressed.jump { ctx.fields.jump } else { -1.0 };
        if way.length > 0.1 && !slow {
            ctx.state.steps += ctx.dt;
            if ctx.state.steps > 0.36 {
                ctx.state.steps = 0.0;
                ctx.child("SndStep").play_one_shot(0.5);
            }
        }
    } else {
        ctx.state.up -= 12.0 * ctx.dt;
    }
    way.y = ctx.state.up;
    ctx.move = way * ctx.dt;
    ctx.state.speed = way.flat.length;
}

fn shoot(ctx) {
    if ctx.state.ammo <= 0 {
        ctx.state.next = ctx.time + 0.35;
        ctx.child("SndEmpty").play_one_shot();
        reload(ctx);
        return;
    }
    ctx.state.ammo -= 1;
    ctx.state.next = ctx.time + 0.11;
    let camera = ctx.state.camera;
    let spread = 0.004 + ctx.state.speed * 0.004 + ctx.state.kick * 0.006;
    let way = (camera.forward + random_in_sphere() * spread).normalized;
    ctx.state.kick = min(ctx.state.kick + 0.9, 5.0);
    ctx.child("SndShot").play_one_shot(0.7);
    ctx.state.flash.light_on = true;
    ctx.state.spark.visible = true;
    ctx.after(0.04, "flash_off");
    arms(ctx, "ArmsFire", 0.03);
    ctx.state.busy = ctx.time + 0.095;
    let hit = ctx.raycast(camera.position, way, 90.0, #{ triggers: false });
    if hit != () {
        let mark = ctx.instantiate("Prefabs/Impact", hit.point);
        if mark != -1 { mark.destroy(0.25); }
        hit.id.send("on_hit", #{ damage: ctx.fields.damage, y: hit.point.y, by: ctx.id });
    }
    ctx.broadcast("on_noise", ctx.position);
    show(ctx);
}

fn flash_off(ctx) {
    ctx.state.flash.light_on = false;
    ctx.state.spark.visible = false;
}

fn reload(ctx) {
    if ctx.state.reloading || ctx.state.reserve <= 0 || ctx.state.ammo >= ctx.fields.magazine { return; }
    ctx.state.reloading = true;
    ctx.child("SndReload").play_one_shot();
    arms(ctx, "ArmsReload", 0.08);
    ctx.after(1.8, "reloaded");
    show(ctx);
}

fn reloaded(ctx) {
    let take = min(ctx.fields.magazine - ctx.state.ammo, ctx.state.reserve);
    ctx.state.ammo += take;
    ctx.state.reserve -= take;
    ctx.state.reloading = false;
    show(ctx);
}

fn hostages(ctx) {
    let near = -1;
    for id in ctx.find_all_tag("hostage") {
        if ctx.distance_to(id) < 2.6 && !(id.component("Hostage").following ?? false) { near = id; }
    }
    ctx.state.hint.text = if near != -1 { "E — вывести заложника" } else { "" };
    if near != -1 && ctx.key_down("E") { near.send("on_follow", ctx.id); }
}

fn on_shot(ctx, damage) {
    if ctx.state.hp <= 0 || (ctx.globals.over ?? false) { return; }
    ctx.state.hp = max(0, ctx.state.hp - damage);
    ctx.child("SndHit").play_one_shot();
    ctx.state.hurt.active = true;
    ctx.cancel("hurt_off");
    ctx.after(0.12, "hurt_off");
    show(ctx);
    if ctx.state.hp <= 0 { ctx.broadcast("on_player_dead"); }
}

fn hurt_off(ctx) { ctx.state.hurt.active = false; }
