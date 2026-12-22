// Правила операции: время, задачи, пауза, итог.
fn fields() { #{ seconds: 360.0, hostages: 2 } }

fn order() { -100 }

fn awake(ctx) {
    ctx.globals.over = false;
    ctx.time_scale = 1.0;
    ctx.state.saved = 0;
    ctx.state.kills = 0;
    ctx.state.left = ctx.fields.seconds;
    ctx.state.paused = false;
}

fn start(ctx) {
    ctx.state.goal = ctx.find("GoalText");
    ctx.state.clock = ctx.find("ClockText");
    ctx.state.panel = ctx.find("Panel");
    ctx.state.title = ctx.find("PanelTitle");
    ctx.state.info = ctx.find("PanelInfo");
    ctx.state.resume = ctx.find("ResumeButton");
    ctx.state.panel.active = false;
    goal(ctx);
}

fn goal(ctx) {
    ctx.state.goal.text = `Заложники у причала: ${ctx.state.saved} из ${ctx.fields.hostages}   Охрана: −${ctx.state.kills}`;
}

fn update(ctx) {
    if ctx.globals.over { return; }
    if ctx.key_down("Escape") { pause(ctx, !ctx.state.paused); }
    if ctx.state.paused { return; }
    ctx.state.left -= ctx.dt;
    let t = max(0.0, ctx.state.left).ceiling().to_int();
    let sec = t % 60;
    ctx.state.clock.text = `${t / 60}:${if sec < 10 { "0" } else { "" }}${sec}`;
    if ctx.state.left <= 0.0 { finish(ctx, false, "Время вышло"); }
}

fn pause(ctx, on) {
    ctx.state.paused = on;
    ctx.time_scale = if on { 0.0 } else { 1.0 };
    ctx.cursor_locked = !on;
    ctx.state.panel.active = on;
    ctx.state.resume.active = on;
    ctx.state.title.text = "Пауза";
    ctx.state.info.text = "WASD — идти, Shift — тихо, Ctrl — присесть, R — перезарядка, E — заложник";
}

fn finish(ctx, won, why) {
    if ctx.globals.over { return; }
    ctx.globals.over = true;
    ctx.cursor_locked = false;
    ctx.child(if won { "SndWin" } else { "SndLose" }).play_one_shot();
    ctx.state.panel.active = true;
    ctx.state.resume.active = false;
    ctx.state.title.text = if won { "Берег снова тихий" } else { "Операция провалена" };
    ctx.state.info.text = `${why}. Нейтрализовано охранников: ${ctx.state.kills}`;
    if won {
        let used = ctx.fields.seconds - ctx.state.left;
        if used < ctx.load("best", 9999.0) { ctx.save("best", used); }
    }
}

fn on_kill(ctx) { ctx.state.kills += 1; goal(ctx); }

fn on_rescued(ctx) {
    ctx.state.saved += 1;
    goal(ctx);
    if ctx.state.saved >= ctx.fields.hostages { finish(ctx, true, "Все заложники на катере"); }
}

fn on_player_dead(ctx) { finish(ctx, false, "Боец ранен"); }
fn on_hostage_dead(ctx) { finish(ctx, false, "Погиб заложник"); }

fn resume(ctx, button) { pause(ctx, false); }
fn restart(ctx, button) { ctx.load_scene("Scenes/Villa"); }
fn to_menu(ctx, button) { ctx.load_scene("Scenes/Main"); }
