//! The teams editor: the `"multiplayer"` section of `project.vide.json`.
//!
//! The data, its limits, the palette and the rules all come from
//! `vide-formats` ([`MultiplayerDoc`], [`vide_formats::teams`]); this module
//! only shows them. A change the model refuses changes nothing and its message
//! is shown. Saving rewrites the `"multiplayer"` member only, on top of what
//! is on disk at that moment (the agent edits the same file).

use crate::gui::{Pal, medium};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, Mesh, Rect, RichText, Sense, Stroke,
    StrokeKind, vec2,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use vide_formats::project::{Multiplayer, MultiplayerDoc, PlayerCollisions};
use vide_formats::teams::{Relation, Rgb, TeamColor, defaults};

/// The project file the editor works on, relative to the project folder.
pub const PROJECT_FILE: &str = "project.vide.json";

pub struct TeamsEditor {
    path: PathBuf,
    doc: Option<MultiplayerDoc>,
    /// The settings as they were last read from the disk.
    base: Multiplayer,
    load_error: Option<String>,
    /// (is an error, text)
    notice: Option<(bool, String)>,
    /// The name fields; applied when they lose focus and before saving.
    names: Vec<String>,
    /// The team whose colour is being edited.
    picking: Option<usize>,
    /// The section on disk changed while there were unsaved edits.
    conflict: bool,
    mtime: Option<SystemTime>,
    checked: Instant,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl TeamsEditor {
    pub fn new(project: &Path) -> TeamsEditor {
        let mut e = TeamsEditor {
            path: project.join(PROJECT_FILE),
            doc: None,
            base: Multiplayer::default(),
            load_error: None,
            notice: None,
            names: vec![],
            picking: None,
            conflict: false,
            mtime: None,
            checked: Instant::now(),
        };
        e.reload();
        e
    }

    pub fn is_for(&self, project: &Path) -> bool {
        self.path == project.join(PROJECT_FILE)
    }

    /// Reads the file again; unsaved edits are lost.
    pub fn reload(&mut self) {
        self.mtime = modified(&self.path);
        self.conflict = false;
        self.picking = None;
        match MultiplayerDoc::load(&self.path) {
            Ok(d) => {
                self.base = d.settings.clone();
                self.doc = Some(d);
                self.load_error = None;
            }
            Err(e) => {
                self.doc = None;
                self.load_error = Some(e.to_string());
            }
        }
        self.sync_names();
    }

    fn sync_names(&mut self) {
        self.names = self.doc.as_ref().map_or_else(Vec::new, |d| {
            d.settings
                .roster
                .teams()
                .iter()
                .map(|t| t.name.clone())
                .collect()
        });
    }

    /// Are there edits that are not on disk?
    pub fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| {
            d.changed()
                || d.settings
                    .roster
                    .teams()
                    .iter()
                    .zip(&self.names)
                    .any(|(t, n)| t.name != *n)
        })
    }

    /// Follows the file on disk while there is nothing to lose.
    pub fn poll(&mut self) {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        if modified(&self.path) != self.mtime && !self.dirty() {
            self.reload();
        }
    }

    pub fn warn(&mut self, text: &str) {
        self.notice = Some((true, text.to_string()));
    }

    /// Runs a change of the settings; a refused one is reported.
    fn change<T>(
        &mut self,
        f: impl FnOnce(&mut Multiplayer) -> Result<T, vide_formats::teams::TeamError>,
    ) -> Option<T> {
        let d = self.doc.as_mut()?;
        match f(&mut d.settings) {
            Ok(v) => {
                self.notice = None;
                Some(v)
            }
            Err(e) => {
                self.notice = Some((true, e.to_string()));
                None
            }
        }
    }

    fn team_name(&self, i: usize) -> Option<String> {
        let d = self.doc.as_ref()?;
        d.settings.roster.teams().get(i).map(|t| t.name.clone())
    }

    /// Applies the name field of team `i`; a refused name is put back.
    fn rename(&mut self, i: usize) -> bool {
        let (Some(old), Some(new)) = (self.team_name(i), self.names.get(i).cloned()) else {
            return true;
        };
        if old == new {
            return true;
        }
        let ok = self.change(|s| s.roster.rename(&old, &new)).is_some();
        if !ok {
            self.names[i] = old;
        }
        ok
    }

    fn add_team(&mut self) {
        let pending = (0..self.names.len()).all(|i| self.rename(i));
        if pending && self.change(|s| s.roster.add_default()).is_some() {
            self.sync_names();
        }
    }

    fn remove_team(&mut self, i: usize) {
        let Some(name) = self.team_name(i) else {
            return;
        };
        if self.change(|s| s.roster.remove(&name)).is_some() {
            self.picking = None;
            self.names.remove(i);
        }
    }

    fn set_color(&mut self, i: usize, color: TeamColor) {
        let Some(name) = self.team_name(i) else {
            return;
        };
        self.change(|s| s.roster.set_color(&name, color));
    }

    fn set_relation(&mut self, a: usize, b: usize, r: Relation) {
        let (Some(a), Some(b)) = (self.team_name(a), self.team_name(b)) else {
            return;
        };
        self.change(|s| s.roster.set_relation(&a, &b, r));
    }

    /// Writes the settings. Without `overwrite`, a section that was changed on
    /// disk in the meantime is reported instead of being replaced.
    pub fn save(&mut self, overwrite: bool) -> bool {
        if !(0..self.names.len()).all(|i| self.rename(i)) {
            return false;
        }
        let Some(mine) = self.doc.as_ref().map(|d| d.settings.clone()) else {
            return false;
        };
        let result = MultiplayerDoc::load(&self.path).and_then(|mut fresh| {
            if !overwrite && fresh.settings != self.base && fresh.settings != mine {
                return Ok(false);
            }
            fresh.settings = mine.clone();
            fresh.save(&self.path).map(|()| true)
        });
        match result {
            Ok(true) => {
                let picking = self.picking;
                self.reload();
                self.picking = picking;
                self.notice = Some((false, "Saved".to_string()));
                true
            }
            Ok(false) => {
                self.conflict = true;
                self.notice = None;
                false
            }
            Err(e) => {
                self.notice = Some((true, format!("Not saved: {e}")));
                false
            }
        }
    }

    /// Draws the editor; `true` when it should be closed.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal) -> bool {
        let mut close = false;
        let save_key = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new("Teams").font(medium(20.0)));
            ui.label(RichText::new(PROJECT_FILE).size(12.0).color(p.text3));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                if ui.button("Close").clicked() {
                    close = true;
                }
                let dirty = self.dirty();
                if ui
                    .add_enabled(dirty, egui::Button::new("Discard"))
                    .clicked()
                {
                    self.reload();
                    self.notice = None;
                }
                let save = ui.add_enabled(dirty, egui::Button::new("Save")).clicked();
                if (save || save_key) && dirty {
                    self.save(false);
                }
            });
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        ui.set_max_width(760.0);
                        self.body_ui(ui, p);
                    });
            });
        close
    }

    fn body_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        if let Some((error, text)) = &self.notice {
            let c = if *error { p.error } else { p.success };
            ui.colored_label(c, text);
            ui.add_space(6.0);
        }
        if self.conflict {
            section(ui, p, "Changed on disk", |ui| {
                ui.label("The multiplayer section of the file was changed while you were editing.");
                ui.horizontal(|ui| {
                    if ui.button("Load theirs").clicked() {
                        self.reload();
                    }
                    if ui.button("Keep mine and save").clicked() {
                        self.save(true);
                    }
                });
            });
        }
        if self.doc.is_none() {
            let why = self.load_error.clone().unwrap_or_default();
            ui.colored_label(p.error, format!("The project cannot be read: {why}"));
            if ui.button("Try again").clicked() {
                self.reload();
            }
            return;
        }
        self.collisions_ui(ui, p);
        self.teams_ui(ui, p);
        self.relations_ui(ui, p);
    }

    fn settings(&self) -> &Multiplayer {
        // only called after `body_ui` has checked that the file was read
        self.doc.as_ref().map_or(&self.base, |d| &d.settings)
    }

    fn collisions_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let current = self.settings().player_collisions;
        let mut picked = None;
        section(ui, p, "Player collisions", |ui| {
            ui.horizontal_wrapped(|ui| {
                for v in PlayerCollisions::VALUES {
                    if ui
                        .selectable_label(v == current, collisions_label(v))
                        .clicked()
                    {
                        picked = Some(v);
                    }
                }
            });
            ui.label(
                RichText::new(collisions_hint(current))
                    .size(12.0)
                    .color(p.text3),
            );
        });
        if let Some(v) = picked {
            self.change(|s| {
                s.player_collisions = v;
                Ok(())
            });
        }
    }

    fn teams_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let roster = &self.settings().roster;
        let teams = roster.teams().to_vec();
        let max = roster.max_teams();
        let own_max = roster.max_teams_setting();
        let title = format!("Teams: {} of {max}", teams.len());
        section(ui, p, &title, |ui| {
            if teams.is_empty() {
                ui.label(RichText::new("No teams: everyone plays for themselves.").color(p.text3));
            }
            for (i, team) in teams.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (rect, r) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
                    paint_color(ui, rect, &team.color);
                    if self.picking == Some(i) {
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(4),
                            Stroke::new(2.0, p.accent),
                            StrokeKind::Outside,
                        );
                    }
                    if r.on_hover_text("Change the colour").clicked() {
                        self.picking = (self.picking != Some(i)).then_some(i);
                    }
                    if let Some(buf) = self.names.get_mut(i) {
                        let edit = egui::TextEdit::singleline(buf)
                            .char_limit(defaults().max_name_chars)
                            .desired_width(240.0);
                        if ui.add(edit).lost_focus() {
                            self.rename(i);
                        }
                    }
                    if ui.button("Remove").clicked() {
                        self.remove_team(i);
                    }
                });
                if self.picking == Some(i) {
                    self.color_ui(ui, p, i, &team.color);
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let room = teams.len() < max;
                if ui
                    .add_enabled(room, egui::Button::new("Add team"))
                    .on_disabled_hover_text("The team limit is reached")
                    .clicked()
                {
                    self.add_team();
                }
                ui.add_space(16.0);
                let mut lower = own_max.is_some();
                if ui.checkbox(&mut lower, "Own limit").changed() {
                    let v = lower.then_some(max);
                    self.change(|s| s.roster.set_max_teams(v));
                }
                if let Some(mut m) = own_max {
                    let least = teams.len().max(1);
                    let drag = egui::DragValue::new(&mut m).range(least..=defaults().max_teams);
                    if ui.add(drag).changed() {
                        self.change(|s| s.roster.set_max_teams(Some(m)));
                    }
                }
            });
        });
    }

    /// The palette and the custom colour or gradient of team `i`.
    fn color_ui(&mut self, ui: &mut egui::Ui, p: &Pal, i: usize, color: &TeamColor) {
        let palette = self.settings().roster.palette().to_vec();
        let mut new = None;
        Frame::new()
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for entry in &palette {
                        let (rect, r) = ui.allocate_exact_size(vec2(32.0, 22.0), Sense::click());
                        paint_color(ui, rect, &entry.color);
                        if r.on_hover_text(&entry.name).clicked() {
                            new = Some(entry.color.clone());
                        }
                    }
                });
                let gradient = matches!(color, TeamColor::Gradient { .. });
                ui.horizontal(|ui| {
                    if ui.selectable_label(!gradient, "Solid").clicked() && gradient {
                        new = Some(TeamColor::Solid(color.primary()));
                    }
                    if ui.selectable_label(gradient, "Gradient").clicked() && !gradient {
                        let c = color.primary();
                        new = Some(TeamColor::Gradient {
                            stops: vec![c, lighter(c)],
                            angle: 0,
                        });
                    }
                });
                let mut stops = color.stops().to_vec();
                let mut angle = color.angle();
                let mut edited = false;
                ui.horizontal_wrapped(|ui| {
                    for stop in &mut stops {
                        let mut rgb = [stop.0, stop.1, stop.2];
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            *stop = Rgb(rgb[0], rgb[1], rgb[2]);
                            edited = true;
                        }
                    }
                    if gradient {
                        let n = stops.len();
                        let more = n < defaults().max_gradient_stops;
                        if ui.add_enabled(more, egui::Button::new("+ stop")).clicked() {
                            stops.push(stops[n - 1]);
                            edited = true;
                        }
                        if ui.add_enabled(n > 2, egui::Button::new("− stop")).clicked() {
                            stops.pop();
                            edited = true;
                        }
                    }
                });
                if gradient {
                    ui.horizontal(|ui| {
                        ui.label("Angle");
                        let slider = egui::Slider::new(&mut angle, 0..=359).suffix("°");
                        edited |= ui.add(slider).changed();
                    });
                }
                if edited {
                    new = Some(if gradient {
                        TeamColor::Gradient { stops, angle }
                    } else {
                        TeamColor::Solid(stops[0])
                    });
                }
            });
        if let Some(c) = new {
            self.set_color(i, c);
        }
    }

    fn relations_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let roster = self.settings().roster.clone();
        let teams = roster.teams();
        if teams.len() < 2 {
            return;
        }
        let mut picked = None;
        section(ui, p, "Relations", |ui| {
            ui.label(
                RichText::new(
                    "Click a cell to go from enemy to ally to neutral. Both directions at once.",
                )
                .size(12.0)
                .color(p.text3),
            );
            egui::ScrollArea::horizontal().show(ui, |ui| {
                // narrow cells: the most teams fit without scrolling
                ui.spacing_mut().button_padding.x = 2.0;
                egui::Grid::new("relations")
                    .spacing(vec2(4.0, 4.0))
                    .show(ui, |ui| {
                        ui.label("");
                        for t in &teams[..teams.len() - 1] {
                            let (rect, r) =
                                ui.allocate_exact_size(vec2(CELL, 14.0), Sense::hover());
                            paint_color(ui, rect, &t.color);
                            r.on_hover_text(&t.name);
                        }
                        ui.end_row();
                        for a in 1..teams.len() {
                            ui.horizontal(|ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                                paint_color(ui, rect, &teams[a].color);
                                ui.label(&teams[a].name);
                            });
                            for b in 0..a {
                                let r = roster.relation_at(a, b);
                                let text = RichText::new(relation_label(r))
                                    .size(12.0)
                                    .color(relation_color(r, p));
                                let cell = egui::Button::new(text).min_size(vec2(CELL, 24.0));
                                let tip = format!("{} and {}", teams[a].name, teams[b].name);
                                if ui.add(cell).on_hover_text(tip).clicked() {
                                    picked = Some((a, b, next_relation(r)));
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(8.0);
            for (a, t) in teams.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&t.name).font(medium(13.0)));
                    for (r, word) in [
                        (Relation::Ally, "friends"),
                        (Relation::Enemy, "enemies"),
                        (Relation::Neutral, "neutral"),
                    ] {
                        let with = related(&roster, a, r);
                        if !with.is_empty() {
                            // the usual case is not worth a list of everybody
                            let all = with.len() == teams.len() - 1 && teams.len() > 2;
                            let list = if all {
                                "everyone else".to_string()
                            } else {
                                with.join(", ")
                            };
                            let text = format!("{word}: {list}");
                            ui.label(RichText::new(text).size(12.0).color(relation_color(r, p)));
                        }
                    }
                });
            }
        });
        if let Some((a, b, r)) = picked {
            self.set_relation(a, b, r);
        }
    }
}

/// The width of a cell of the relations table.
const CELL: f32 = 52.0;

fn section(ui: &mut egui::Ui, p: &Pal, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(p.card)
        .corner_radius(16)
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(medium(15.0)));
            ui.add_space(6.0);
            add(ui);
        });
    ui.add_space(12.0);
}

fn collisions_label(v: PlayerCollisions) -> &'static str {
    match v {
        PlayerCollisions::Off => "Off",
        PlayerCollisions::All => "Everyone",
        PlayerCollisions::Allies => "Own team and allies",
        PlayerCollisions::Enemies => "Enemies",
    }
}

fn collisions_hint(v: PlayerCollisions) -> &'static str {
    match v {
        PlayerCollisions::Off => "Players pass through each other.",
        PlayerCollisions::All => "Every player blocks every other.",
        PlayerCollisions::Allies => "Players of one team or of friendly teams block each other.",
        PlayerCollisions::Enemies => "Enemies block each other; without teams that is everyone.",
    }
}

fn relation_label(r: Relation) -> &'static str {
    match r {
        Relation::Enemy => "Enemy",
        Relation::Ally => "Ally",
        Relation::Neutral => "Neutral",
    }
}

fn relation_color(r: Relation, p: &Pal) -> Color32 {
    match r {
        Relation::Enemy => p.error,
        Relation::Ally => p.success,
        Relation::Neutral => p.text3,
    }
}

fn next_relation(r: Relation) -> Relation {
    match r {
        Relation::Enemy => Relation::Ally,
        Relation::Ally => Relation::Neutral,
        Relation::Neutral => Relation::Enemy,
    }
}

/// The other teams that stand to team `a` like `r`.
fn related(roster: &vide_formats::teams::Roster, a: usize, r: Relation) -> Vec<&str> {
    roster
        .teams()
        .iter()
        .enumerate()
        .filter(|&(b, _)| b != a && roster.relation_at(a, b) == r)
        .map(|(_, t)| t.name.as_str())
        .collect()
}

fn lighter(c: Rgb) -> Rgb {
    let up = |v: u8| v + (255 - v) / 2;
    Rgb(up(c.0), up(c.1), up(c.2))
}

/// The colour at `t` (0..=1) along evenly spaced stops.
fn at(stops: &[Rgb], t: f32) -> Color32 {
    let last = stops.len().saturating_sub(1);
    let x = t.clamp(0.0, 1.0) * last as f32;
    let i = (x as usize).min(last.saturating_sub(1));
    let a = stops.get(i).copied().unwrap_or_default();
    let b = stops.get(i + 1).copied().unwrap_or(a);
    let f = x - i as f32;
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f).round() as u8;
    Color32::from_rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

/// A team colour filling `rect`; the angle turns clockwise from left-to-right.
fn paint_color(ui: &egui::Ui, rect: Rect, color: &TeamColor) {
    fill_color(ui.painter(), rect, color);
    // a white or black team must not melt into the background
    let edge = Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 90));
    ui.painter()
        .rect_stroke(rect, CornerRadius::same(4), edge, StrokeKind::Inside);
}

fn fill_color(painter: &egui::Painter, rect: Rect, color: &TeamColor) {
    if let TeamColor::Solid(c) = color {
        painter.rect_filled(
            rect,
            CornerRadius::same(4),
            Color32::from_rgb(c.0, c.1, c.2),
        );
        return;
    }
    let (sin, cos) = f32::from(color.angle()).to_radians().sin_cos();
    let reach = cos.abs() * rect.width() + sin.abs() * rect.height();
    // a grid of vertices, fine enough for the most stops at any angle
    const NX: u32 = 32;
    const NY: u32 = 8;
    let mut mesh = Mesh::default();
    for y in 0..=NY {
        for x in 0..=NX {
            let pos = rect.min
                + vec2(
                    rect.width() * x as f32 / NX as f32,
                    rect.height() * y as f32 / NY as f32,
                );
            let d = pos - rect.center();
            let t = (d.x * cos + d.y * sin) / reach.max(1.0) + 0.5;
            mesh.colored_vertex(pos, at(color.stops(), t));
        }
    }
    for y in 0..NY {
        for x in 0..NX {
            let a = y * (NX + 1) + x;
            let b = a + NX + 1;
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = "{\n  \"version\": 1,\n  \"type\": \"scene\",\n  \"scene\": {\"name\": \"Main\", \"type\": \"Node2D\"}\n}\n";

    /// A project folder of its own, removed afterwards.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Project {
            let dir =
                std::env::temp_dir().join(format!("videx-teams-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(PROJECT_FILE), SCENE).unwrap();
            Project(dir)
        }

        fn text(&self) -> String {
            std::fs::read_to_string(self.0.join(PROJECT_FILE)).unwrap()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(e: &TeamsEditor) -> Vec<String> {
        e.settings()
            .roster
            .teams()
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }

    #[test]
    fn edits_are_saved_and_read_back() {
        let pr = Project::new("save");
        let mut e = TeamsEditor::new(&pr.0);
        assert!(!e.dirty());
        e.add_team();
        e.add_team();
        e.names[0] = "Reds".to_string();
        assert!(e.dirty());
        e.set_relation(1, 0, Relation::Neutral);
        e.change(|s| {
            s.player_collisions = PlayerCollisions::Allies;
            Ok(())
        });
        assert!(e.save(false), "{:?}", e.notice);
        assert!(!e.dirty());

        let again = TeamsEditor::new(&pr.0);
        assert_eq!(names(&again)[0], "Reds");
        assert_eq!(again.settings().roster.relation_at(0, 1), Relation::Neutral);
        assert_eq!(again.settings().player_collisions, PlayerCollisions::Allies);
        assert!(pr.text().contains("\"scene\": {\"name\": \"Main\""));
    }

    #[test]
    fn refused_changes_are_reported_and_change_nothing() {
        let pr = Project::new("refused");
        let mut e = TeamsEditor::new(&pr.0);
        for _ in 0..defaults().max_teams {
            e.add_team();
        }
        assert_eq!(e.names.len(), defaults().max_teams);
        e.add_team();
        assert!(e.notice.as_ref().is_some_and(|n| n.0));
        assert_eq!(e.names.len(), defaults().max_teams);

        let before = names(&e);
        e.names[1] = before[0].clone();
        assert!(!e.save(false), "a duplicate name must stop the save");
        assert_eq!(names(&e), before);
        assert_eq!(e.names, before);
        assert_eq!(pr.text(), SCENE);
    }

    #[test]
    fn removing_a_team_keeps_the_names_in_step() {
        let pr = Project::new("remove");
        let mut e = TeamsEditor::new(&pr.0);
        for _ in 0..3 {
            e.add_team();
        }
        let before = names(&e);
        e.remove_team(1);
        assert_eq!(names(&e), [before[0].clone(), before[2].clone()]);
        assert_eq!(e.names, names(&e));
    }

    #[test]
    fn other_changes_on_disk_survive_a_save() {
        let pr = Project::new("merge");
        let mut e = TeamsEditor::new(&pr.0);
        e.add_team();
        std::fs::write(pr.0.join(PROJECT_FILE), SCENE.replace("Main", "Other")).unwrap();
        assert!(e.save(false), "{:?}", e.notice);
        assert!(pr.text().contains("Other"));
        assert!(pr.text().contains("\"multiplayer\""));
    }

    #[test]
    fn a_section_changed_on_disk_is_not_overwritten_unasked() {
        let pr = Project::new("conflict");
        let mut mine = TeamsEditor::new(&pr.0);
        mine.add_team();
        let mut theirs = TeamsEditor::new(&pr.0);
        theirs.change(|s| {
            s.player_collisions = PlayerCollisions::All;
            Ok(())
        });
        assert!(theirs.save(false));
        let on_disk = pr.text();

        assert!(!mine.save(false));
        assert!(mine.conflict);
        assert_eq!(pr.text(), on_disk);
        assert!(mine.save(true));
        assert_eq!(
            TeamsEditor::new(&pr.0).settings().player_collisions,
            PlayerCollisions::Off
        );
    }

    #[test]
    fn an_unreadable_project_is_reported() {
        let pr = Project::new("broken");
        std::fs::write(pr.0.join(PROJECT_FILE), "{nope").unwrap();
        let mut e = TeamsEditor::new(&pr.0);
        assert!(e.load_error.is_some() && !e.dirty());
        assert!(!e.save(false));
        assert_eq!(pr.text(), "{nope");
        draw(&mut e);
    }

    #[test]
    fn gradients_run_through_their_stops() {
        let s = [Rgb(0, 0, 0), Rgb(200, 100, 50), Rgb(255, 255, 255)];
        assert_eq!(at(&s, 0.0), Color32::from_rgb(0, 0, 0));
        assert_eq!(at(&s, 0.5), Color32::from_rgb(200, 100, 50));
        assert_eq!(at(&s, 1.0), Color32::from_rgb(255, 255, 255));
        assert_eq!(at(&s, 7.0), Color32::from_rgb(255, 255, 255));
    }

    /// Lays the editor out without a window.
    fn draw(e: &mut TeamsEditor) {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let ui_font = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(egui::FontFamily::Name("medium".into()), ui_font);
        ctx.set_fonts(fonts);
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let p = crate::gui::pal(ui.ctx());
                e.ui(ui, &p);
            });
            // there is no renderer to hand the textures to
            out.textures_delta.clear();
        }
    }

    #[test]
    fn a_full_roster_with_an_open_picker_draws() {
        let pr = Project::new("draw");
        let mut e = TeamsEditor::new(&pr.0);
        draw(&mut e);
        for _ in 0..defaults().max_teams {
            e.add_team();
        }
        e.picking = Some(defaults().max_teams - 1);
        e.conflict = true;
        draw(&mut e);
    }
}
