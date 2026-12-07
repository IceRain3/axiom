//! Read-only animation preview independent of scene history and game Play mode.
use super::Desktop;
use egui::Context;
use std::time::Instant;

impl Desktop {
    pub(super) fn animation_ui(&mut self, ctx: &Context) {
        let now = Instant::now();
        let elapsed = now
            .duration_since(self.animation_last)
            .as_secs_f32()
            .min(0.1);
        self.animation_last = now;
        let Some(player) = &mut self.animation else {
            return;
        };
        if !self.show_animation || self.play.is_some() {
            player.stop();
            self.animation_pose = None;
            return;
        }
        let mut open = self.show_animation;
        let mut active = self.animation_pose.is_some();
        let mut changed = false;
        if active && player.playing() {
            if let Err(error) = player.advance(elapsed) {
                self.status = error.to_string();
                active = false;
            }
            changed = true;
        }
        egui::Window::new("Animation")
            .open(&mut open)
            .default_width(370.0)
            .show(ctx, |ui| {
                ui.heading(&player.clip().name);
                ui.label(format!(
                    "{} tracks | {:.2} s",
                    player.clip().tracks.len(),
                    player.clip().duration
                ));
                ui.horizontal(|ui| {
                    if ui
                        .button(if player.playing() {
                            "Pause"
                        } else {
                            "Play clip"
                        })
                        .clicked()
                    {
                        if player.playing() {
                            player.pause();
                        } else {
                            player.play();
                            active = true;
                        }
                        changed = true;
                    }
                    if ui.button("Stop preview").clicked() {
                        player.stop();
                        active = false;
                    }
                    if ui.button("Preview start").clicked() {
                        player.stop();
                        active = true;
                        changed = true;
                    }
                });
                let mut time = player.time();
                if ui
                    .add(
                        egui::Slider::new(&mut time, 0.0..=player.clip().duration).text("Time (s)"),
                    )
                    .changed()
                {
                    player.pause();
                    if let Err(error) = player.seek(time) {
                        self.status = error.to_string();
                    } else {
                        active = true;
                        changed = true;
                    }
                }
                let mut looping = player.looping();
                if ui.checkbox(&mut looping, "Loop").changed() {
                    player.set_looping(looping);
                }
                let mut speed = player.speed();
                if ui
                    .add(egui::Slider::new(&mut speed, -4.0..=4.0).text("Speed"))
                    .changed()
                {
                    if let Err(error) = player.set_speed(speed) {
                        self.status = error.to_string();
                    }
                }
                ui.label("Preview is read-only. Stop restores the authored scene.");
            });
        self.show_animation = open;
        if !open || !active {
            player.stop();
            self.animation_pose = None;
        } else if changed || self.animation_pose.is_none() {
            match player.pose(self.editor.scene()) {
                Ok(pose) => {
                    self.drag = None;
                    self.preview = None;
                    self.animation_pose = Some(pose);
                }
                Err(error) => {
                    self.status = error.to_string();
                    player.stop();
                    self.animation_pose = None;
                }
            }
        }
    }
}
