// Главное меню.
fn start(ctx) {
    ctx.time_scale = 1.0;
    ctx.cursor_locked = false;
    ctx.globals.level = ctx.globals.level ?? 1;
    ctx.state.help = ctx.find("HelpPanel");
    ctx.state.help.active = false;
    ctx.state.label = ctx.find("LevelLabel");
    let best = ctx.load("best", 0.0);
    let text = ctx.find("BestText");
    text.text = if best > 0.0 { "Лучшее время: " + best.to_int() + " с" } else { "Операция ещё не пройдена" };
    show(ctx);
}

fn show(ctx) {
    ctx.state.label.text = "Сложность: " + if ctx.globals.level == 2 { "опытный" } else { "обычная" };
}

fn click(ctx) { ctx.child("SndClick").play_one_shot(); }
fn play(ctx, button) { click(ctx); ctx.load_scene("Scenes/Villa"); }
fn level(ctx, button) { click(ctx); ctx.globals.level = 3 - ctx.globals.level; show(ctx); }
fn help(ctx, button) { click(ctx); ctx.state.help.active = !ctx.state.help.active; }
fn leave(ctx, button) { ctx.quit(); }
