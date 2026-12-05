//! The F3 "Audio" panel (#2076): the mix as it stands. The buses as the tree
//! they are, each with the game's volume, the player's, its duck and its
//! low-pass; every sound playing, who asked for it and how far off it is;
//! what was let go (out of earshot, stolen by the cap) and the names that
//! are no sound or bus; and the switch for the `audio` debug view.
//!
//! The panel holds plain data. While it is open its `sync` copies the run's
//! [`AudioSystem`](crate::AudioSystem) into a [`MixView`]; closed, it reads
//! nothing.

use super::view::{bus_color, ViewParts, CULLED, REFUSED, STOLEN, VIEW};
use crate::bus::LOWPASS_OPEN;
use crate::engine::account::{BusLine, DuckLine, Mark, MarkKind, Playing};
use crate::{AudioSystem, MixCounts};
use flint_core::components as comp;
use flint_core::sound::SoundReport;
use flint_ecs::FlintWorld;
use flint_package::debug_view::ShownViews;
use flint_package::egui::{self, Color32, RichText};
use flint_package::panels::{DebugPanel, PanelCtx, PanelScene};

pub const AUDIO_DEBUG_PANEL: &str = "Audio";

/// The most sounds listed; the rest are counted.
const ROWS: usize = 16;
/// The most recent one-shots let go that are listed.
const LET_GO_ROWS: usize = 5;
/// A level bar, points.
const BAR: egui::Vec2 = egui::vec2(44.0, 8.0);
const WARNING: Color32 = Color32::from_rgb(240, 120, 90);

/// The mix, as the panel shows it.
#[derive(Debug, Clone, Default)]
pub struct MixView {
    /// What the mixer says it runs; `None` with no mixer.
    pub counts: Option<MixCounts>,
    /// Where it is mixed.
    pub mixer: &'static str,
    /// The page holds the mix.
    pub held: bool,
    pub buses: Vec<BusLine>,
    /// Each sound playing, and its entity's name.
    pub playing: Vec<(Playing, Option<String>)>,
    /// The last seconds' one-shots, oldest first.
    pub marks: Vec<Mark>,
    pub report: SoundReport,
}

impl MixView {
    /// The run's sound as it stands.
    pub fn of(system: &AudioSystem, world: &FlintWorld) -> Self {
        Self {
            counts: system.mix_counts(),
            mixer: system.engine.mixer_name(),
            held: system.engine.is_held(),
            buses: system.engine.bus_lines(),
            playing: system
                .playing()
                .into_iter()
                .map(|p| {
                    let name = p.entity.and_then(|id| world.get_name(id));
                    let name = name.map(str::to_string);
                    (p, name)
                })
                .collect(),
            marks: system.engine.marks().cloned().collect(),
            report: system.report(),
        }
    }
}

#[derive(Default)]
pub struct AudioDebugPanel {
    open: bool,
    dirty: bool,
    pub mix: MixView,
    /// Whether the view is drawn
    pub drawing: bool,
    pub parts: ViewParts,
}

fn color32([r, g, b, a]: [f32; 4]) -> Color32 {
    let [r, g, b, a] = [r, g, b, a].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// A legend row: a short line in the colour, then what it means.
fn swatch(ui: &mut egui::Ui, color: [f32; 4], label: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 10.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        egui::Stroke::new(2.5, color32(color)),
    );
    ui.label(label);
}

/// A dot in the bus's colour, the one the world's lines have.
fn dot(ui: &mut egui::Ui, color: [f32; 4]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 10.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 3.5, color32(color));
}

/// A bus's level: its own share filled, and what reaches the listener of it
/// through the buses above drawn over it, brighter.
fn level_bar(ui: &mut egui::Ui, line: &BusLine) {
    let (rect, response) = ui.allocate_exact_size(BAR, egui::Sense::hover());
    let [r, g, b, _] = bus_color(line.bus);
    let part = |share: f64| {
        let mut part = rect;
        part.set_width(rect.width() * share.clamp(0.0, 1.0) as f32);
        part
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, Color32::from_black_alpha(120));
    painter.rect_filled(part(line.own), 2.0, color32([r, g, b, 0.35]));
    painter.rect_filled(part(line.total), 2.0, color32([r, g, b, 1.0]));
    response.on_hover_text(format!(
        "{:.2} of a sound on it, {:.2} with the buses above",
        line.own, line.total
    ));
}

/// A duck as the panel words it, and whether it is worth a colour: how far
/// down it is while it dips, else what it ducks under.
fn duck_words(duck: &DuckLine) -> (String, bool) {
    let moving = duck.now_db < -0.05;
    let words = if moving {
        format!("{:.1} dB", duck.now_db)
    } else {
        format!("under {}", duck.under)
    };
    (words, moving)
}

/// A low-pass's cutoff, or nothing while it is open.
fn lowpass_words(hz: f64) -> Option<String> {
    (hz < LOWPASS_OPEN).then(|| {
        if hz >= 1000.0 {
            format!("{:.1} kHz", hz / 1000.0)
        } else {
            format!("{hz:.0} Hz")
        }
    })
}

/// A sound's name without its folder or its kind: the whole one is the
/// hover's.
fn short_name(sound: &str) -> &str {
    let file = sound.rsplit('/').next().unwrap_or(sound);
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => file,
    }
}

/// How far off a sound is and what the distance leaves of it.
fn where_words(p: &Playing) -> String {
    match &p.placed {
        None => "not placed".to_string(),
        Some(at) if at.distance >= at.falloff.max => {
            format!("{:.1} > {:.0} m", at.distance, at.falloff.max)
        }
        Some(at) => format!("{:.1} m · {:.2}", at.distance, at.gain),
    }
}

/// Its volume, and its pitch when that isn't 1.
fn level_words(p: &Playing) -> String {
    if (p.pitch - 1.0).abs() < 0.005 {
        format!("{:.2}", p.volume)
    } else {
        format!("{:.2} ×{:.2}", p.volume, p.pitch)
    }
}

impl AudioDebugPanel {
    fn header(&self, ui: &mut egui::Ui) {
        let mix = &self.mix;
        match &mix.counts {
            Some(c) => ui
                .label(format!(
                    "{}, {} paused · {} at most",
                    super::view::counted(c.live_voices(), "voice"),
                    c.paused_voices,
                    mix.report.peak_voices,
                ))
                .on_hover_text(format!("mixed on the {}", mix.mixer)),
            None => ui.weak("No mixer: nothing is heard, and plays are only counted."),
        };
        if mix.held {
            ui.colored_label(WARNING, "Held: the page is hidden.");
        }
    }

    fn buses(&self, ui: &mut egui::Ui) {
        egui::Grid::new("audio_buses")
            .num_columns(5)
            .striped(true)
            .show(ui, |ui| {
                for (head, says) in [
                    ("bus", "the buses, each under its parent"),
                    ("game", "the volume the game gives it"),
                    ("you", "the player's own volume over the game's"),
                    (
                        "duck, cut",
                        "how far its duck has it down, and its low-pass",
                    ),
                    ("level", "dim: a sound on it; bright: with the buses above"),
                ] {
                    ui.weak(head).on_hover_text(says);
                }
                ui.end_row();
                for line in &self.mix.buses {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0 * line.depth as f32);
                        dot(ui, bus_color(line.bus));
                        ui.label(&line.name);
                    });
                    ui.label(format!("{:.2}", line.game));
                    ui.label(format!("{:.2}", line.player));
                    ui.horizontal(|ui| {
                        let cut = lowpass_words(line.lowpass);
                        if let Some(duck) = &line.duck {
                            let (words, moving) = duck_words(duck);
                            let text = RichText::new(words);
                            ui.label(if moving {
                                text.color(color32(bus_color(line.bus))).strong()
                            } else {
                                text.weak()
                            })
                            .on_hover_text(format!(
                                "{} dB while {} sounds",
                                duck.by_db, duck.under
                            ));
                        }
                        match cut {
                            Some(cut) => {
                                ui.label(cut).on_hover_text("its low-pass's cutoff");
                            }
                            None if line.duck.is_none() => {
                                ui.weak("-");
                            }
                            None => {}
                        }
                    });
                    level_bar(ui, line);
                    ui.end_row();
                }
            });
    }

    fn sounds(&self, ui: &mut egui::Ui) {
        let playing = &self.mix.playing;
        if playing.is_empty() {
            ui.weak("Nothing is playing.");
            return;
        }
        egui::Grid::new("audio_sounds")
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for (head, says) in [
                    (
                        "sound, by",
                        "the file, and the entity or part of the game that played it",
                    ),
                    ("volume", "its volume, and its pitch when that isn't 1"),
                    (
                        "where",
                        "how far off it is, and what the distance leaves of it",
                    ),
                ] {
                    ui.weak(head).on_hover_text(says);
                }
                ui.end_row();
                for (p, entity) in playing.iter().take(ROWS) {
                    let faint = |text: String| {
                        let text = RichText::new(text);
                        if p.culled {
                            text.color(color32(CULLED))
                        } else {
                            text
                        }
                    };
                    let by = entity.clone().unwrap_or_else(|| p.asker.word().to_string());
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            dot(ui, if p.culled { CULLED } else { bus_color(p.bus) });
                            ui.label(faint(short_name(&p.sound).to_string()))
                                .on_hover_text(&p.sound);
                            if p.looping {
                                ui.weak("loop");
                            }
                        });
                        ui.label(RichText::new(by).small().weak());
                    });
                    ui.label(faint(level_words(p)));
                    let place = ui.label(faint(where_words(p)));
                    if p.culled {
                        place.on_hover_text("paused: nobody can hear it");
                    }
                    ui.end_row();
                }
            });
        if playing.len() > ROWS {
            ui.weak(format!("and {} more", playing.len() - ROWS));
        }
    }

    /// What was let go, and the names that are nothing.
    fn let_go(&self, ui: &mut egui::Ui) {
        let r = &self.mix.report;
        ui.label(format!(
            "{} started · {} past their max · {} stolen · {} still decoding",
            r.started, r.refused, r.stolen, r.undecoded
        ));
        let recent = self
            .mix
            .marks
            .iter()
            .rev()
            .filter(|m| m.kind != MarkKind::Played);
        for mark in recent.take(LET_GO_ROWS) {
            let (color, what) = match mark.kind {
                MarkKind::Refused => (REFUSED, "past its max"),
                _ => (STOLEN, "stolen"),
            };
            let at = mark
                .distance
                .map(|d| format!(" at {d:.1} m"))
                .unwrap_or_default();
            ui.colored_label(
                color32(color),
                format!("{} {what}{at}", short_name(&mark.sound)),
            );
        }
        for (what, names) in [("sound", &r.unknown_sounds), ("bus", &r.unknown_buses)] {
            for (name, times) in names {
                ui.colored_label(WARNING, format!("no {what} \"{name}\" (asked {times}x)"));
            }
        }
    }

    fn view_switch(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(&mut self.drawing, "Draw the audio view")
            .on_hover_text("--debug-mode audio from the command line")
            .changed()
        {
            self.dirty = true;
        }
        ui.add_enabled_ui(self.drawing, |ui| {
            ui.horizontal(|ui| {
                for (on, label) in [
                    (&mut self.parts.reach, "reach"),
                    (&mut self.parts.listening, "listener"),
                    (&mut self.parts.marks, "one-shots"),
                ] {
                    if ui.checkbox(on, label).changed() {
                        self.dirty = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                swatch(ui, CULLED, "paused");
                swatch(ui, REFUSED, "refused");
                swatch(ui, STOLEN, "stolen");
            });
            ui.weak("Solid sphere: full volume inside. Dashed: silent past it.");
        });
    }
}

impl DebugPanel for AudioDebugPanel {
    fn name(&self) -> &str {
        AUDIO_DEBUG_PANEL
    }

    fn weight(&self) -> u32 {
        20
    }

    /// Write a ticked box back, mirror the switch, and while the panel is
    /// open copy the mix.
    fn sync(&mut self, ctx: &mut PanelCtx) {
        if self.dirty {
            ctx.resources
                .get_or_insert_with(ShownViews::default)
                .set(VIEW, self.drawing);
            ctx.resources.insert(self.parts);
            self.dirty = false;
        }
        self.drawing = ctx
            .resources
            .get::<ShownViews>()
            .is_some_and(|shown| shown.shows(VIEW));
        if let Some(parts) = ctx.resources.get::<ViewParts>() {
            self.parts = *parts;
        }
        if self.open {
            self.mix = super::system_of(ctx.resources)
                .map(|system| MixView::of(system, ctx.world))
                .unwrap_or_default();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.header(ui);
        ui.add_space(4.0);
        self.buses(ui);
        ui.separator();
        self.sounds(ui);
        ui.separator();
        self.let_go(ui);
        ui.separator();
        self.view_switch(ui);
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn toggle(&mut self) {
        self.open = !self.open;
    }

    fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The Audio panel when the scene has a sound, or a script, which may play
/// one, at the kernel's `ScenePanels` point.
pub(super) fn for_scene(scene: &PanelScene) -> Option<Box<dyn DebugPanel>> {
    [comp::AUDIO_SOURCE, comp::AUDIO_TRIGGER, comp::SCRIPT]
        .into_iter()
        .any(|c| !scene.world.entities_with_component(c).is_empty())
        .then(|| Box::<AudioDebugPanel>::default() as Box<dyn DebugPanel>)
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
