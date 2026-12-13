//! The window: a native egui app (no web view). Its look follows the DeepSeek
//! Harness web client (MIT): the same palette for light and dark, a sidebar on
//! the left, one centred conversation column, a turn folded into "Done in N s"
//! with a row per tool and per thought, a rounded composer that turns into an
//! approval card when a tool waits for the person, and settings as a dialog
//! with a section list.

use crate::account;
use crate::agent::{Event, ServerStatus, Session, Usage};
use crate::attach::{self, Attachment, Kind};
use crate::config::{self, Config, ServerConfig};
use crate::plugins::{self, Origin, Plugin};
use crate::ui::{self as panel, PanelInfo};
use crate::update;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Pos2,
    Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind, Vec2, vec2,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub fn run(cfg: Config, project: PathBuf) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("videx")
            .with_app_id("videx")
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([560.0, 420.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "videx",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, cfg, project)))),
    )
    .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Palette: the Harness design tokens (ui-theme/styles/design-platform.css).

#[derive(Clone, Copy)]
pub(crate) struct Pal {
    pub(crate) dark: bool,
    pub(crate) base: Color32,
    pub(crate) sidebar: Color32,
    pub(crate) nav_active: Color32,
    pub(crate) card: Color32,
    pub(crate) input: Color32,
    pub(crate) bubble: Color32,
    pub(crate) code: Color32,
    pub(crate) text: Color32,
    pub(crate) text2: Color32,
    pub(crate) text3: Color32,
    pub(crate) caption: Color32,
    pub(crate) border: Color32,
    pub(crate) border_strong: Color32,
    pub(crate) hover: Color32,
    pub(crate) accent: Color32,
    pub(crate) success: Color32,
    pub(crate) error: Color32,
    pub(crate) warn: Color32,
    pub(crate) warn_border: Color32,
    pub(crate) warn_fill: Color32,
    pub(crate) primary_fill: Color32,
    pub(crate) primary_text: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub(crate) fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

const LIGHT: Pal = Pal {
    dark: false,
    base: rgb(255, 255, 255),
    sidebar: rgb(249, 250, 251),
    nav_active: rgb(235, 238, 242),
    card: rgb(245, 246, 247),
    input: rgb(255, 255, 255),
    bubble: rgb(237, 243, 254),
    code: rgb(249, 250, 251),
    text: rgb(15, 17, 21),
    text2: rgb(97, 102, 107),
    text3: rgb(129, 133, 140),
    caption: rgb(173, 178, 184),
    border: Color32::from_rgba_premultiplied(0, 0, 0, 26),
    border_strong: Color32::from_rgba_premultiplied(0, 0, 0, 41),
    hover: Color32::from_rgba_premultiplied(2, 3, 4, 15),
    accent: rgb(65, 118, 230),
    success: rgb(34, 197, 94),
    error: rgb(236, 19, 19),
    warn: rgb(245, 158, 11),
    warn_border: rgb(247, 173, 49),
    warn_fill: rgb(254, 245, 231),
    primary_fill: rgb(15, 17, 21),
    primary_text: rgb(255, 255, 255),
};

const DARK: Pal = Pal {
    dark: true,
    base: rgb(21, 21, 23),
    sidebar: rgb(27, 27, 28),
    nav_active: rgb(67, 69, 74),
    card: rgb(35, 35, 36),
    input: rgb(44, 44, 46),
    bubble: rgb(44, 44, 46),
    code: rgb(27, 27, 28),
    text: rgb(249, 250, 251),
    text2: rgb(207, 211, 214),
    text3: rgb(173, 178, 184),
    caption: rgb(129, 133, 140),
    border: Color32::from_rgba_premultiplied(31, 31, 31, 31),
    border_strong: Color32::from_rgba_premultiplied(51, 51, 51, 51),
    hover: Color32::from_rgba_premultiplied(20, 20, 20, 20),
    accent: rgb(86, 134, 254),
    success: rgb(34, 197, 94),
    error: rgb(242, 90, 90),
    warn: rgb(245, 158, 11),
    warn_border: rgb(247, 173, 49),
    warn_fill: rgb(39, 36, 31),
    primary_fill: rgb(249, 250, 251),
    primary_text: rgb(15, 17, 21),
};

pub(crate) fn pal(ctx: &egui::Context) -> Pal {
    if ctx.theme() == egui::Theme::Dark {
        DARK
    } else {
        LIGHT
    }
}

const COLUMN: f32 = 748.0; // the conversation's width
pub(crate) const BODY: f32 = 14.0;
pub(crate) const SECONDARY: f32 = 13.0;

pub(crate) fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// The desktop's own fonts (the Harness uses the system UI font), with
/// egui's built-in ones behind them for anything they lack (emoji).
fn setup_fonts(ctx: &egui::Context) {
    fn fc(pattern: &str) -> Option<Vec<u8>> {
        let out = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", pattern])
            .output()
            .ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        if path.ends_with(".ttf") || path.ends_with(".otf") || path.ends_with(".ttc") {
            std::fs::read(path).ok()
        } else {
            None
        }
    }
    let mut defs = egui::FontDefinitions::default();
    let mut add = |name: &str, data: Option<Vec<u8>>, family: FontFamily| {
        if let Some(d) = data {
            defs.font_data
                .insert(name.into(), Arc::new(egui::FontData::from_owned(d)));
            defs.families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    };
    add("ui", fc("sans-serif"), FontFamily::Proportional);
    add("mono", fc("monospace"), FontFamily::Monospace);
    let medium = fc("sans-serif:weight=medium").or_else(|| fc("sans-serif:bold"));
    let fallback: Vec<String> = defs.families[&FontFamily::Proportional].clone();
    if let Some(d) = medium {
        defs.font_data
            .insert("ui-medium".into(), Arc::new(egui::FontData::from_owned(d)));
        let mut fam = vec!["ui-medium".to_string()];
        fam.extend(fallback);
        defs.families.insert(FontFamily::Name("medium".into()), fam);
    } else {
        defs.families
            .insert(FontFamily::Name("medium".into()), fallback);
    }
    ctx.set_fonts(defs);
}

fn apply_theme(ctx: &egui::Context, theme: &str) {
    ctx.set_theme(match theme {
        "light" => egui::ThemePreference::Light,
        "dark" => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    });
}

fn visuals(p: Pal) -> egui::Visuals {
    let mut v = if p.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.base;
    v.window_fill = p.base;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(20);
    v.window_shadow = Shadow {
        offset: [0, 4],
        blur: 24,
        spread: 0,
        color: alpha(Color32::BLACK, if p.dark { 0.4 } else { 0.08 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: alpha(Color32::BLACK, if p.dark { 0.4 } else { 0.08 }),
    };
    v.extreme_bg_color = p.input;
    v.faint_bg_color = p.card;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = alpha(p.accent, 0.25);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.override_text_color = Some(p.text);
    v.error_fg_color = p.error;
    v.warn_fg_color = p.warn;
    let w = &mut v.widgets;
    for (s, fill) in [
        (&mut w.noninteractive, Color32::TRANSPARENT),
        (&mut w.inactive, Color32::TRANSPARENT),
        (&mut w.hovered, p.hover),
        (&mut w.active, p.hover),
        (&mut w.open, p.hover),
    ] {
        s.corner_radius = CornerRadius::same(8);
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.fg_stroke = Stroke::new(1.0, p.text);
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.hovered.bg_stroke = Stroke::new(1.0, p.caption);
    w.active.bg_stroke = Stroke::new(1.0, p.text3);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text2);
    v
}

// ---------------------------------------------------------------------------
// Line icons drawn with the painter (the Harness uses an SVG sprite).

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Icon {
    Plus,
    ArrowUp,
    Stop,
    ChevronDown,
    ChevronRight,
    Check,
    Cross,
    Gear,
    Folder,
    Sidebar,
    Copy,
    Paperclip,
    Chat,
    Server,
    Model,
    Warning,
    Doc,
    Lines,
    Teams,
    User,
}

pub(crate) fn draw_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) / 16.0; // drawn on a 16-unit grid
    let p = |x: f32, y: f32| Pos2::new(c.x + (x - 8.0) * s, c.y + (y - 8.0) * s);
    let st = Stroke::new(1.3 * s.max(0.9), color);
    let line = |a: Pos2, b: Pos2| {
        painter.line_segment([a, b], st);
    };
    let poly = |pts: &[Pos2]| {
        for w in pts.windows(2) {
            painter.line_segment([w[0], w[1]], st);
        }
    };
    match icon {
        Icon::User => {
            painter.circle_stroke(p(8.0, 5.5), 2.8 * s, st);
            poly(&[
                p(2.5, 14.0),
                p(3.5, 11.0),
                p(6.0, 9.8),
                p(10.0, 9.8),
                p(12.5, 11.0),
                p(13.5, 14.0),
            ]);
        }
        Icon::Teams => {
            painter.circle_stroke(p(5.5, 5.5), 2.2 * s, st);
            painter.circle_stroke(p(11.0, 6.0), 1.8 * s, st);
            poly(&[p(2.0, 13.0), p(3.0, 10.0), p(8.0, 10.0), p(9.0, 13.0)]);
            poly(&[p(10.5, 10.0), p(13.0, 10.0), p(14.0, 12.5)]);
        }
        Icon::Plus => {
            line(p(8.0, 3.0), p(8.0, 13.0));
            line(p(3.0, 8.0), p(13.0, 8.0));
        }
        Icon::ArrowUp => {
            let st = Stroke::new(1.8 * s, color);
            painter.line_segment([p(8.0, 13.0), p(8.0, 3.5)], st);
            painter.line_segment([p(4.0, 7.5), p(8.0, 3.5)], st);
            painter.line_segment([p(12.0, 7.5), p(8.0, 3.5)], st);
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(p(4.5, 4.5), p(11.5, 11.5)),
                CornerRadius::same(2),
                color,
            );
        }
        Icon::ChevronDown => poly(&[p(4.5, 6.5), p(8.0, 10.0), p(11.5, 6.5)]),
        Icon::ChevronRight => poly(&[p(6.5, 4.5), p(10.0, 8.0), p(6.5, 11.5)]),
        Icon::Check => poly(&[p(3.5, 8.5), p(6.5, 11.5), p(12.5, 4.5)]),
        Icon::Cross => {
            line(p(4.5, 4.5), p(11.5, 11.5));
            line(p(11.5, 4.5), p(4.5, 11.5));
        }
        Icon::Gear => {
            painter.circle_stroke(c, 2.2 * s, st);
            painter.circle_stroke(c, 5.0 * s, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment(
                    [c + d * 5.0 * s, c + d * 6.8 * s],
                    Stroke::new(1.8 * s, color),
                );
            }
        }
        Icon::Folder => poly(&[
            p(2.5, 4.0),
            p(6.5, 4.0),
            p(8.0, 5.5),
            p(13.5, 5.5),
            p(13.5, 12.5),
            p(2.5, 12.5),
            p(2.5, 4.0),
        ]),
        Icon::Sidebar => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.5, 3.5), p(13.5, 12.5)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            line(p(6.5, 3.5), p(6.5, 12.5));
        }
        Icon::Copy => {
            painter.rect_stroke(
                Rect::from_min_max(p(5.5, 5.5), p(13.0, 13.0)),
                CornerRadius::same((1.5 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            poly(&[p(3.0, 10.5), p(3.0, 3.0), p(10.5, 3.0)]);
        }
        Icon::Paperclip => {
            poly(&[
                p(10.5, 5.0),
                p(5.5, 10.0),
                p(5.5, 11.5),
                p(7.0, 12.5),
                p(12.0, 7.5),
                p(12.0, 4.5),
                p(10.0, 3.0),
                p(4.0, 9.0),
                p(4.0, 12.0),
            ]);
        }
        Icon::Chat => {
            poly(&[
                p(3.0, 3.5),
                p(13.0, 3.5),
                p(13.0, 10.5),
                p(7.5, 10.5),
                p(4.5, 13.0),
                p(4.5, 10.5),
                p(3.0, 10.5),
                p(3.0, 3.5),
            ]);
        }
        Icon::Server => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.5, 3.0), p(13.5, 7.5)),
                CornerRadius::same((1.5 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(2.5, 8.5), p(13.5, 13.0)),
                CornerRadius::same((1.5 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            painter.circle_filled(p(5.0, 5.25), 0.9 * s, color);
            painter.circle_filled(p(5.0, 10.75), 0.9 * s, color);
        }
        Icon::Model => {
            painter.rect_stroke(
                Rect::from_min_max(p(4.0, 4.0), p(12.0, 12.0)),
                CornerRadius::same((2.0 * s) as u8),
                st,
                StrokeKind::Middle,
            );
            for k in [6.0, 10.0] {
                line(p(k, 1.5), p(k, 4.0));
                line(p(k, 12.0), p(k, 14.5));
                line(p(1.5, k), p(4.0, k));
                line(p(12.0, k), p(14.5, k));
            }
        }
        Icon::Doc => {
            poly(&[
                p(4.0, 2.5),
                p(9.5, 2.5),
                p(12.5, 5.5),
                p(12.5, 13.5),
                p(4.0, 13.5),
                p(4.0, 2.5),
            ]);
            poly(&[p(9.5, 2.5), p(9.5, 5.5), p(12.5, 5.5)]);
        }
        Icon::Lines => {
            for (y, w) in [(4.0, 10.0), (7.0, 10.0), (10.0, 10.0), (13.0, 6.0)] {
                line(p(3.0, y), p(3.0 + w, y));
            }
        }
        Icon::Warning => {
            poly(&[p(8.0, 2.5), p(14.0, 13.0), p(2.0, 13.0), p(8.0, 2.5)]);
            line(p(8.0, 6.5), p(8.0, 9.5));
            painter.circle_filled(p(8.0, 11.3), 0.8 * s, color);
        }
    }
}

/// A square icon button with the Harness' hover tint.
fn icon_button(ui: &mut egui::Ui, icon: Icon, size: f32, tip: &str) -> Response {
    let p = pal(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if r.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.hover);
    }
    draw_icon(
        ui.painter(),
        rect.shrink(size * 0.22),
        icon,
        if r.hovered() { p.text } else { p.text2 },
    );
    if tip.is_empty() {
        r
    } else {
        r.on_hover_text(tip)
    }
}

/// A row of the sidebar: icon + label (+ a trailing caption), full width.
fn nav_row(ui: &mut egui::Ui, icon: Icon, label: &str, trailing: &str, active: bool) -> Response {
    let p = pal(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let fill = if active {
        p.nav_active
    } else if r.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    let ir = Rect::from_center_size(
        Pos2::new(rect.left() + 20.0, rect.center().y),
        Vec2::splat(16.0),
    );
    draw_icon(ui.painter(), ir, icon, p.text2);
    let font = FontId::proportional(BODY);
    let max = rect.width() - 44.0 - if trailing.is_empty() { 0.0 } else { 40.0 };
    // one line, cut with an ellipsis (a long chat title must not wrap)
    let first = label.lines().next().unwrap_or("");
    let galley = ui
        .painter()
        .layout_no_wrap(truncate_to(ui, first, max), font, p.text);
    ui.painter().galley(
        Pos2::new(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    if !trailing.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            trailing,
            FontId::proportional(12.0),
            p.text3,
        );
    }
    r
}

/// A pill-shaped button (bordered), as in the composer's toolbar.
fn pill(ui: &mut egui::Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = pal(ui.ctx());
    let font = FontId::proportional(SECONDARY);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, p.text2);
    let w = galley.size().x + 20.0 + if icon.is_some() { 20.0 } else { 0.0 } + 14.0;
    let (rect, r) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    ui.painter().rect(
        rect,
        CornerRadius::same(15),
        if r.hovered() {
            p.hover
        } else {
            Color32::TRANSPARENT
        },
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 10.0;
    if let Some(i) = icon {
        draw_icon(
            ui.painter(),
            Rect::from_min_size(Pos2::new(x, rect.center().y - 7.0), Vec2::splat(14.0)),
            i,
            p.text2,
        );
        x += 20.0;
    }
    ui.painter().galley(
        Pos2::new(x, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text2,
    );
    draw_icon(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(rect.right() - 22.0, rect.center().y - 6.0),
            Vec2::splat(12.0),
        ),
        Icon::ChevronDown,
        p.text3,
    );
    r
}

/// A solid (primary) or outlined (secondary) button, Harness style.
pub(crate) fn button(ui: &mut egui::Ui, label: &str, primary: bool, enabled: bool) -> Response {
    let p = pal(ui.ctx());
    let font = medium(BODY);
    let (fg, fill, stroke) = if primary {
        (
            p.primary_text,
            if enabled { p.primary_fill } else { p.caption },
            Stroke::NONE,
        )
    } else {
        (
            if enabled { p.text } else { p.caption },
            Color32::TRANSPARENT,
            Stroke::new(1.0, p.border_strong),
        )
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let (rect, r) = ui.allocate_exact_size(
        vec2(galley.size().x + 32.0, 36.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if r.hovered() && enabled && !primary {
        p.hover
    } else {
        fill
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, fg);
    r
}

fn short_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M tok", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}K tok", n as f64 / 1e3)
    } else {
        format!("{n} tok")
    }
}

fn duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{}s", s.max(1))
    } else {
        format!("{}m {}s", s / 60, s % 60)
    }
}

// ---------------------------------------------------------------------------
// The conversation as the window keeps it.

enum Step {
    Thinking(String),
    Text(String),
    Tool {
        name: String,
        args: String,
        result: Option<(String, bool, Vec<Vec<u8>>)>,
    },
    Notice(String),
}

struct Turn {
    user: String,
    atts: Vec<Attachment>,
    steps: Vec<Step>,
    start: Instant,
    took: Option<Duration>,
    error: Option<String>,
    tokens_before: u64,
    tokens: u64,
    open: Option<bool>,
}

impl Turn {
    /// The final answer: the text after the last tool, once the turn is done.
    fn answer_index(&self) -> Option<usize> {
        self.took?;
        let i = self
            .steps
            .iter()
            .rposition(|s| matches!(s, Step::Text(_)))?;
        if self.steps[i + 1..]
            .iter()
            .any(|s| matches!(s, Step::Tool { .. }))
        {
            None
        } else {
            Some(i)
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Section {
    Account,
    Models,
    Plugins,
    Servers,
    General,
}

struct App {
    cfg: Config,
    project: PathBuf,
    session: Option<Session>,
    rx: Receiver<Event>,
    tx: Sender<Event>,
    ctx: egui::Context,

    turns: Vec<Turn>,
    banner: Vec<(bool, String)>,
    input: String,
    attached: Vec<Attachment>,
    thumbs: HashMap<u64, egui::TextureHandle>,
    composer_focused: bool,
    servers: Vec<ServerStatus>,
    connecting: bool,
    running: bool,
    usage: Usage,
    confirms: Vec<(u64, String, String)>,
    textures: HashMap<(usize, usize, usize), egui::TextureHandle>,
    expanded: HashMap<(usize, usize), bool>,
    sidebar: bool,
    focus_input: bool,

    settings: Option<Settings>,
    /// The Login button and its panel (sidebar, bottom).
    login: crate::login::LoginUi,

    /// The plugins' panels, the open one and what it shows.
    panels: Vec<PanelInfo>,
    open_panel: Option<PanelInfo>,
    view: panel::View,
    panel_tx: Sender<(PanelInfo, Result<Value, String>)>,
    panel_rx: Receiver<(PanelInfo, Result<Value, String>)>,
    panel_loading: bool,
    /// One request at a time per panel; the next ones wait here (a newer
    /// render replaces a waiting one). The time the current one started.
    panel_queue: std::collections::VecDeque<(String, Value)>,
    panel_since: Option<std::time::Instant>,
    panel_notice: Option<(bool, String)>,
    /// The first panel opens by itself once, when the project has one.
    panel_auto: bool,
    /// The plugin panel shown last, for the Plugins button.
    last_panel: Option<PanelInfo>,

    /// A newer videx (Downloads or the site) and what is being done with it.
    upd: Option<update::Update>,
    upd_state: UpdState,
    upd_rx: Receiver<UpdMsg>,
    upd_tx: Sender<UpdMsg>,
    upd_checked: std::time::Instant,

    /// The project's files and the tabs open beside the chat.
    files: crate::files::Files,

    /// The teams editor of the project, whether it is on screen, and whether
    /// closing with unsaved teams has been refused once.
    teams: Option<crate::teams::TeamsEditor>,
    teams_open: bool,
    close_refused: bool,
}

enum UpdState {
    Idle,
    Installing,
    /// Installed in place of this program: restart to use it.
    Done(PathBuf),
    Failed(String),
}

enum UpdMsg {
    Found(Option<update::Update>),
    Installed(Result<PathBuf, String>),
}

struct Settings {
    section: Section,
    cfg: Config,
    servers: Vec<ServerDraft>,
    test: Option<Receiver<Result<(), String>>>,
    test_result: String,
    plugins: PluginsDraft,
    account: AccountDraft,
}

/// The ViDE account in Settings: what is saved, and a sign-in, refresh or
/// sign-out running in the background.
#[derive(Default)]
struct AccountDraft {
    saved: Option<account::Saved>,
    job: Option<(Receiver<AccountJob>, Arc<AtomicBool>)>,
    /// Signing in: the address the browser was sent to (to open it again).
    url: Option<String>,
    message: Option<(bool, String)>,
}

enum AccountJob {
    Url(String),
    Login(Result<account::Saved, String>),
    Refresh(Result<account::Saved, String>),
    Logout(Result<(), String>),
}

impl Drop for AccountDraft {
    /// Closing the settings stops a sign-in that is still waiting.
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.job {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl AccountDraft {
    fn start(
        &mut self,
        ctx: &egui::Context,
        f: impl FnOnce(&Sender<AccountJob>, &Arc<AtomicBool>) + Send + 'static,
    ) {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            f(&tx, &c);
            ctx.request_repaint();
        });
        self.job = Some((rx, cancel));
        self.message = None;
    }

    fn login(&mut self, ctx: &egui::Context) {
        let repaint = ctx.clone();
        self.start(ctx, move |tx, cancel| {
            let r = account::login(
                |url| {
                    let _ = tx.send(AccountJob::Url(url.to_string()));
                    repaint.request_repaint();
                    let _ = account::open_browser(url);
                },
                cancel,
            );
            let _ = tx.send(AccountJob::Login(r));
        });
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        let Some(s) = self.saved.clone() else { return };
        self.start(ctx, move |tx, _| {
            let _ = tx.send(AccountJob::Refresh(account::refresh(&s)));
        });
    }

    fn logout(&mut self, ctx: &egui::Context) {
        self.start(ctx, |tx, _| {
            let _ = tx.send(AccountJob::Logout(account::logout()));
        });
    }

    fn poll(&mut self) {
        let Some((rx, _)) = &self.job else { return };
        while let Ok(j) = rx.try_recv() {
            match j {
                AccountJob::Url(u) => self.url = Some(u),
                AccountJob::Login(r) => {
                    self.job = None;
                    self.url = None;
                    match r {
                        Ok(s) => {
                            self.message =
                                Some((false, format!("Signed in as {}.", s.account.label())));
                            self.saved = Some(s);
                        }
                        Err(e) => self.message = Some((true, e)),
                    }
                    return;
                }
                AccountJob::Refresh(r) => {
                    self.job = None;
                    match r {
                        Ok(s) => self.saved = Some(s),
                        Err(e) => {
                            if e == account::SIGNED_OUT {
                                self.saved = None;
                            }
                            self.message = Some((true, e));
                        }
                    }
                    return;
                }
                AccountJob::Logout(r) => {
                    self.job = None;
                    self.saved = None;
                    self.message = Some(match r {
                        Ok(()) => (false, "Signed out.".into()),
                        Err(e) => (true, e),
                    });
                    return;
                }
            }
        }
    }
}

#[derive(Default)]
struct PluginsDraft {
    list: Vec<Plugin>,
    errors: Vec<String>,
    /// A folder picked for installing, with its manifest, waiting for a yes.
    pending: Option<(PathBuf, plugins::Manifest)>,
    working: Option<Receiver<Result<String, String>>>,
    message: Option<(bool, String)>,
    new_id: String,
    /// A new plugin was made here: open it once the settings close.
    open: Option<PathBuf>,
    /// The plugin list changed on disk: reconnect on Apply.
    changed: bool,
}

struct ServerDraft {
    s: ServerConfig,
    args: String,
    preload: String,
    open: bool,
}

fn draft(s: ServerConfig) -> ServerDraft {
    ServerDraft {
        args: s.args.join(" "),
        preload: s.preload.join(", "),
        s,
        open: false,
    }
}

impl App {
    fn new(cc: &eframe::CreationContext, cfg: Config, project: PathBuf) -> App {
        setup_fonts(&cc.egui_ctx);
        cc.egui_ctx
            .set_visuals_of(egui::Theme::Light, visuals(LIGHT));
        cc.egui_ctx.set_visuals_of(egui::Theme::Dark, visuals(DARK));
        cc.egui_ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(10.0, 5.0);
            s.spacing.interact_size.y = 28.0;
            s.text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(BODY));
            s.text_styles
                .insert(egui::TextStyle::Button, FontId::proportional(BODY));
            s.text_styles
                .insert(egui::TextStyle::Small, FontId::proportional(12.0));
            s.text_styles
                .insert(egui::TextStyle::Monospace, FontId::monospace(12.5));
            s.text_styles.insert(egui::TextStyle::Heading, medium(20.0));
        });
        apply_theme(&cc.egui_ctx, &cfg.theme);
        cc.egui_ctx.set_zoom_factor(cfg.zoom());
        let (tx, rx) = channel();
        let (panel_tx, panel_rx) = channel();
        let (upd_tx, upd_rx) = channel();
        let mut app = App {
            cfg,
            project,
            session: None,
            rx,
            tx,
            ctx: cc.egui_ctx.clone(),
            turns: vec![],
            banner: vec![],
            input: String::new(),
            attached: vec![],
            thumbs: HashMap::new(),
            composer_focused: false,
            servers: vec![],
            connecting: true,
            running: false,
            usage: Usage::default(),
            confirms: vec![],
            textures: HashMap::new(),
            expanded: HashMap::new(),
            sidebar: true,
            focus_input: true,
            settings: None,
            login: Default::default(),
            panels: vec![],
            open_panel: None,
            view: panel::View::default(),
            panel_tx,
            panel_rx,
            panel_loading: false,
            panel_queue: Default::default(),
            panel_since: None,
            panel_notice: None,
            panel_auto: true,
            last_panel: None,
            upd: None,
            upd_state: UpdState::Idle,
            upd_rx,
            upd_tx,
            upd_checked: std::time::Instant::now(),
            files: crate::files::Files::new(PathBuf::new()),
            teams: None,
            teams_open: false,
            close_refused: false,
        };
        app.check_update(true);
        app.start();
        app
    }

    fn start(&mut self) {
        self.connecting = true;
        self.remember_project();
        self.files.set_root(self.project.clone());
        if self
            .teams
            .as_ref()
            .is_some_and(|t| !t.is_for(&self.project))
        {
            self.teams = None;
            self.teams_open = false;
        }
        if let Some(s) = &self.session {
            s.reopen(self.cfg.clone(), self.project.clone());
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.session = Some(Session::start(
            self.cfg.clone(),
            self.project.clone(),
            Arc::new(move |e| {
                let _ = tx.send(e);
                ctx.request_repaint();
            }),
        ));
    }

    fn turn(&mut self) -> Option<&mut Turn> {
        self.turns.last_mut().filter(|t| t.took.is_none())
    }

    fn pump(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Ready { servers, .. } => {
                    self.connecting = false;
                    self.banner.retain(|(err, _)| !err);
                    for s in &servers {
                        if let Some(err) = &s.error {
                            self.banner.push((true, err.clone()));
                        }
                    }
                    self.servers = servers;
                    self.panels = self
                        .session
                        .as_ref()
                        .map(|s| s.panels())
                        .unwrap_or_default();
                    match self.open_panel.clone() {
                        Some(op) if op.server.is_empty() => {}
                        Some(op) if self.panels.contains(&op) => self.render_panel(),
                        Some(_) => self.close_panel(),
                        None if self.panel_auto && !self.panels.is_empty() => {
                            self.open(self.panels[0].clone())
                        }
                        None => {}
                    }
                    self.panel_auto = false;
                }
                Event::Text(t) => {
                    if let Some(turn) = self.turn() {
                        match turn.steps.last_mut() {
                            Some(Step::Text(s)) => s.push_str(&t),
                            _ => {
                                if !t.trim().is_empty() {
                                    turn.steps.push(Step::Text(t.trim_start().to_string()))
                                }
                            }
                        }
                    }
                }
                Event::Reasoning(t) => {
                    if let Some(turn) = self.turn() {
                        match turn.steps.last_mut() {
                            Some(Step::Thinking(s)) => s.push_str(&t),
                            _ => turn.steps.push(Step::Thinking(t)),
                        }
                    }
                }
                Event::ToolCall { tool, args, .. } => {
                    if let Some(turn) = self.turn() {
                        turn.steps.push(Step::Tool {
                            name: tool,
                            args,
                            result: None,
                        });
                    }
                }
                Event::ToolDone {
                    tool,
                    text,
                    images,
                    is_error,
                    ..
                } => {
                    if let Some(turn) = self.turn() {
                        let slot = turn.steps.iter_mut().rev().find_map(|s| match s {
                            Step::Tool { name, result, .. }
                                if *name == tool && result.is_none() =>
                            {
                                Some(result)
                            }
                            _ => None,
                        });
                        match slot {
                            Some(r) => *r = Some((text, is_error, images)),
                            None => turn.steps.push(Step::Tool {
                                name: tool,
                                args: String::new(),
                                result: Some((text, is_error, images)),
                            }),
                        }
                    }
                }
                Event::Usage(u) => {
                    self.usage = u;
                    let total = u.prompt_tokens + u.completion_tokens;
                    if let Some(turn) = self.turn() {
                        turn.tokens = total - turn.tokens_before;
                    }
                }
                Event::Notice(t) => match self.turns.last_mut() {
                    Some(turn) => turn.steps.push(Step::Notice(t)),
                    None => self.banner.push((false, t)),
                },
                Event::Confirm { id, tool, args } => self.confirms.push((id, tool, args)),
                Event::Done { error, .. } => {
                    self.running = false;
                    self.focus_input = true;
                    // what the agent changed shows in the open panel
                    if self.open_panel.is_some() {
                        self.render_panel();
                    }
                    if let Some(turn) = self.turns.last_mut() {
                        turn.took = Some(turn.start.elapsed());
                        turn.error = error;
                    }
                }
            }
        }
    }

    /// Looks for a newer videx in a thread: Downloads, and the site when
    /// `site` (at start; Downloads again every minute).
    fn check_update(&mut self, site: bool) {
        self.upd_checked = std::time::Instant::now();
        let url = if site {
            self.cfg.update_url.clone()
        } else {
            "off".into()
        };
        let (tx, ctx) = (self.upd_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let found = update::check(&url).ok().flatten();
            let _ = tx.send(UpdMsg::Found(found));
            ctx.request_repaint();
        });
    }

    fn pump_update(&mut self) {
        while let Ok(m) = self.upd_rx.try_recv() {
            match m {
                UpdMsg::Found(u) => {
                    // a newer find wins; a site answer is not lost to a later
                    // Downloads look, but a file that is gone is forgotten
                    let file = matches!(
                        self.upd.as_ref().map(|x| &x.source),
                        Some(update::Source::File(_))
                    );
                    let idle = matches!(self.upd_state, UpdState::Idle | UpdState::Failed(_));
                    if (u.is_some() || file) && idle {
                        self.upd = u;
                    }
                }
                UpdMsg::Installed(Ok(t)) => self.upd_state = UpdState::Done(t),
                UpdMsg::Installed(Err(e)) => self.upd_state = UpdState::Failed(e),
            }
        }
        if matches!(self.upd_state, UpdState::Idle)
            && self.upd_checked.elapsed() > std::time::Duration::from_secs(60)
        {
            self.check_update(false);
        }
    }

    /// The update button, at the bottom of the sidebar.
    fn update_shown(&self) -> bool {
        self.upd.is_some()
    }

    fn update_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let Some(u) = self.upd.clone() else {
            return;
        };
        let state = std::mem::replace(&mut self.upd_state, UpdState::Idle);
        let mut next = state;
        card(ui, |ui| {
            ui.vertical(|ui| match &next {
                UpdState::Idle | UpdState::Failed(_) => {
                    ui.label(
                        RichText::new(format!("videx {} is ready", u.version)).font(medium(14.0)),
                    );
                    let from = match &u.source {
                        update::Source::File(_) => "in Downloads",
                        update::Source::Url { .. } => "on vide.mefox.dev",
                    };
                    ui.label(
                        RichText::new(format!(
                            "you have {}, the new one is {from}",
                            update::current()
                        ))
                        .size(12.0)
                        .color(p.text3),
                    )
                    .on_hover_text(u.from());
                    if let UpdState::Failed(e) = &next {
                        ui.add(egui::Label::new(RichText::new(e).size(12.0).color(p.error)).wrap());
                    }
                    if button(ui, "Update", true, !self.running)
                        .on_hover_text(
                            "Puts the new version in place of this one (the old one stays as .old)",
                        )
                        .clicked()
                    {
                        let tx = self.upd_tx.clone();
                        let ctx = self.ctx.clone();
                        std::thread::spawn(move || {
                            let r =
                                update::target().and_then(|t| update::install(&u, &t).map(|_| t));
                            let _ = tx.send(UpdMsg::Installed(r));
                            ctx.request_repaint();
                        });
                        next = UpdState::Installing;
                    }
                }
                UpdState::Installing => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new(format!("Installing {}…", u.version)).size(13.0));
                    });
                }
                UpdState::Done(t) => {
                    ui.label(
                        RichText::new(format!("videx {} is installed", u.version))
                            .font(medium(14.0)),
                    );
                    if button(ui, "Restart", true, !self.running).clicked() {
                        match update::restart(t) {
                            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => next = UpdState::Failed(e),
                        }
                    }
                }
            });
        });
        self.upd_state = next;
    }

    fn open(&mut self, p: PanelInfo) {
        self.view = panel::View::default();
        self.panel_notice = None;
        self.panel_queue.clear();
        self.panel_loading = false;
        self.panel_since = None;
        self.last_panel = Some(p.clone());
        self.open_panel = Some(p);
        self.render_panel();
    }

    fn close_panel(&mut self) {
        self.open_panel = None;
        self.panel_queue.clear();
        self.panel_loading = false;
        self.panel_since = None;
        self.view = panel::View::default();
        self.panel_notice = None;
        if let Some(s) = &self.session {
            s.set_context(String::new());
        }
    }

    fn panel_request(&mut self, method: &str, params: Value) {
        if self.panel_loading {
            // a render asked again while one waits is the same render
            if method == panel::RENDER {
                self.panel_queue.retain(|(m, _)| m != panel::RENDER);
            }
            self.panel_queue.push_back((method.to_string(), params));
            return;
        }
        let (Some(p), Some(s)) = (self.open_panel.clone(), &self.session) else {
            return;
        };
        self.panel_loading = true;
        self.panel_since = Some(std::time::Instant::now());
        let (tx, ctx) = (self.panel_tx.clone(), self.ctx.clone());
        let who = p.clone();
        s.ui_request(&p.server, method, params, move |r| {
            let _ = tx.send((who, r));
            ctx.request_repaint();
        });
    }

    fn render_panel(&mut self) {
        if let Some(p) = &self.open_panel
            && !p.server.is_empty()
        {
            let params = json!({"panel": p.id});
            self.panel_request(panel::RENDER, params);
        }
    }

    fn pump_panel(&mut self) {
        while let Ok((who, r)) = self.panel_rx.try_recv() {
            if self.open_panel.as_ref() != Some(&who) {
                continue; // an answer for a panel closed since
            }
            self.panel_loading = false;
            self.panel_since = None;
            match r {
                Err(e) => self.panel_notice = Some((true, e)),
                Ok(v) => {
                    let a = panel::parse_answer(&v);
                    if let Some(t) = a.ui {
                        self.view.set_tree(t);
                    }
                    if let Some(n) = a.notice {
                        self.panel_notice = Some((false, n));
                    }
                    if let (Some(c), Some(s)) = (a.context, &self.session) {
                        s.set_context(format!("[{}] {c}", who.title));
                    }
                    if let Some(ask) = a.ask {
                        self.input = ask;
                        self.focus_input = true;
                    }
                    if let Some(f) = a.open {
                        self.files.open(std::path::Path::new(&f));
                    }
                }
            }
            // the next waiting request
            if let Some((m, p)) = self.panel_queue.pop_front() {
                self.panel_request(&m, p);
            }
        }
    }

    /// The open plugin panel, on the right.
    fn panel_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let Some(info) = self.open_panel.clone() else {
            return;
        };
        ui.add_space(4.0);
        ui.label(RichText::new("Plugins").size(12.0).color(p.text3));
        let mut switch = None;
        ui.horizontal(|ui| {
            ui.set_height(36.0);
            for pi in &self.panels {
                let on = *pi == info;
                let r = ui
                    .add(egui::Button::selectable(
                        on,
                        RichText::new(&pi.title).font(medium(14.0)),
                    ))
                    .on_hover_text(format!("From the plugin {}", pi.server));
                if r.clicked() && !on {
                    switch = Some(pi.clone());
                }
            }
            if self.panel_loading {
                ui.add(egui::Spinner::new().size(12.0).color(p.text3));
                // a slow plugin says how long it is taking
                if let Some(t) = self.panel_since
                    && t.elapsed().as_secs() >= 2
                {
                    ui.label(
                        RichText::new(format!("{} s", t.elapsed().as_secs()))
                            .size(12.0)
                            .color(p.text3),
                    );
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(500));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Icon::Cross, 28.0, "Close the panel").clicked() {
                    self.close_panel();
                }
                if !info.server.is_empty()
                    && ui
                        .small_button("Reload")
                        .on_hover_text(
                            "Start the plugins again (a plugin being made is built first)",
                        )
                        .clicked()
                    && !self.running
                {
                    self.start();
                }
                if !info.server.is_empty() && ui.small_button("Refresh").clicked() {
                    self.render_panel();
                }
            });
        });
        if let Some(pi) = switch {
            self.open(pi);
            return;
        }
        if self.open_panel.is_none() {
            return;
        }
        if let Some((err, text)) = self.panel_notice.clone() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(&text).size(12.5).color(if err {
                        p.error
                    } else {
                        p.success
                    }))
                    .wrap(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Cross, 20.0, "").clicked() {
                        self.panel_notice = None;
                    }
                });
            });
        }
        ui.separator();
        if info.server.is_empty() {
            self.files.tree_ui(ui, &p);
            return;
        }
        let events = egui::ScrollArea::vertical()
            .id_salt("plugin-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.view.tree.is_null() && !self.panel_loading {
                    ui.label(RichText::new("The plugin drew nothing.").color(p.text3));
                }
                self.view.show(ui)
            })
            .inner;
        for e in events {
            let params = e.params(&info.id, &self.view.state);
            self.panel_request(panel::EVENT, params);
        }
    }

    fn send(&mut self) {
        let text = self.input.trim().to_string();
        if (text.is_empty() && self.attached.is_empty()) || self.running {
            return;
        }
        if !self.cfg.ready() {
            self.open_settings(Section::Models);
            return;
        }
        let atts: Vec<Attachment> = self.attached.drain(..).collect();
        let (message, images) = attach::compose(&text, &atts);
        let tokens_before = self.usage.prompt_tokens + self.usage.completion_tokens;
        self.turns.push(Turn {
            user: text,
            atts,
            steps: vec![],
            start: Instant::now(),
            took: None,
            error: None,
            tokens_before,
            tokens: 0,
            open: None,
        });
        if !images.is_empty()
            && !self.cfg.vision
            && let Some(t) = self.turns.last_mut()
        {
            t.steps.push(Step::Notice(
                "The model does not see images: the pictures were not sent.".into(),
            ));
        }
        self.input.clear();
        self.running = true;
        if let Some(s) = &self.session {
            s.send(message, images);
        }
    }

    /// Keeps the open project for the next launch (only the path changes in
    /// the settings file; the key and everything else stay as they are).
    fn remember_project(&mut self) {
        if !self.project.join("project.vide.json").exists() {
            return;
        }
        let path = self.project.to_string_lossy().into_owned();
        if self.cfg.last_project == path {
            return;
        }
        if Config::set_last_project(&path).is_ok() {
            self.cfg.last_project = path;
        }
    }

    fn open_teams(&mut self) {
        if !self.teams.as_ref().is_some_and(|t| t.is_for(&self.project)) {
            self.teams = Some(crate::teams::TeamsEditor::new(&self.project));
        }
        self.files.active = None;
        self.teams_open = true;
    }

    /// Unsaved teams: show them with a warning instead of losing them.
    fn keep_teams(&mut self, warning: &str) -> bool {
        let Some(t) = self.teams.as_mut().filter(|t| t.dirty()) else {
            return false;
        };
        t.warn(warning);
        self.files.active = None;
        self.teams_open = true;
        true
    }

    fn new_chat(&mut self) {
        if self.running {
            return;
        }
        self.teams_open = false;
        if let Some(s) = &self.session {
            s.reset();
        }
        self.turns.clear();
        self.textures.clear();
        self.expanded.clear();
        self.banner.retain(|(err, _)| *err);
        self.focus_input = true;
    }

    fn pick_project(&mut self) {
        if self.running {
            return;
        }
        if self.keep_teams("Save or discard the teams before opening another project.") {
            return;
        }
        if let Some(d) = rfd::FileDialog::new()
            .set_directory(&self.project)
            .pick_folder()
        {
            self.project = crate::agent::find_project(&d, "project.vide.json");
            self.new_chat();
            self.start();
        }
    }

    fn attach(&mut self, name: String, bytes: &[u8]) {
        self.attached.push(Attachment::from_file(&name, bytes));
    }

    /// A texture for a picture, cached by its bytes.
    fn thumb(&mut self, ctx: &egui::Context, png: &[u8]) -> Option<egui::TextureHandle> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        png.hash(&mut h);
        let key = h.finish();
        if let Some(t) = self.thumbs.get(&key) {
            return Some(t.clone());
        }
        let img = image::load_from_memory(png).ok()?.to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
        let t = ctx.load_texture(format!("thumb-{key}"), color, egui::TextureOptions::NEAREST);
        self.thumbs.insert(key, t.clone());
        Some(t)
    }

    fn texture(
        &mut self,
        ctx: &egui::Context,
        key: (usize, usize, usize),
        png: &[u8],
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.textures.get(&key) {
            return Some(t.clone());
        }
        let img = image::load_from_memory(png).ok()?.to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
        let t = ctx.load_texture(format!("img-{key:?}"), color, egui::TextureOptions::NEAREST); // pixel art stays sharp
        self.textures.insert(key, t.clone());
        Some(t)
    }

    fn open_settings(&mut self, section: Section) {
        let servers = self.cfg.servers().into_iter().map(draft).collect();
        let (list, errors) = plugins::discover(&self.project);
        self.settings = Some(Settings {
            section,
            cfg: self.cfg.clone(),
            servers,
            test: None,
            test_result: String::new(),
            plugins: PluginsDraft {
                list,
                errors,
                ..Default::default()
            },
            account: AccountDraft {
                saved: account::load(),
                job: None,
                url: None,
                message: None,
            },
        });
        if let Some(st) = &mut self.settings {
            // the name or the username may have changed on Telegram
            st.account.refresh(&self.ctx);
        }
    }

    fn project_name(&self) -> String {
        self.project
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.project.display().to_string())
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        self.pump();
        self.pump_panel();
        self.pump_update();
        self.files.poll();
        if self.files.active.is_some() {
            self.teams_open = false;
        }
        if self.teams_open
            && let Some(t) = &mut self.teams
        {
            t.poll();
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        // the first request to close with unsaved teams shows them instead
        if ctx.input(|i| i.viewport().close_requested())
            && !self.close_refused
            && self.keep_teams("Unsaved teams. Save or discard them, or close again to quit.")
        {
            self.close_refused = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // Ctrl+= / Ctrl+- are remembered for the next start
        let z = ctx.zoom_factor();
        if (z - self.cfg.zoom()).abs() > 0.01 {
            self.cfg.zoom = z;
            let _ = self.cfg.save();
        }
        if self.files.loading() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else if !self.files.tabs.is_empty()
            || self
                .open_panel
                .as_ref()
                .is_some_and(|p| p.server.is_empty())
        {
            // open files follow the disk (the agent changes them)
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        let p = pal(ctx);

        // a long paste into the input becomes an attachment, like a file
        if self.composer_focused && self.settings.is_none() {
            let mut big = vec![];
            ctx.input_mut(|i| {
                i.events.retain(|e| match e {
                    egui::Event::Paste(t) if t.len() >= attach::PASTE_AS_ATTACHMENT => {
                        big.push(t.clone());
                        false
                    }
                    _ => true,
                })
            });
            for t in big {
                self.attached.push(Attachment::pasted(t));
            }
        }
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            let name = f.path().display().to_string();
            match f.bytes() {
                Ok(b) => self.attach(name, &b),
                Err(e) => self.banner.push((true, format!("{name}: {e}"))),
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && self.running
            && let Some(s) = &self.session
        {
            s.stop();
        }

        if self.sidebar {
            egui::Panel::left("sidebar")
                .exact_size(264.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.sidebar)
                        .inner_margin(Margin::symmetric(12, 12)),
                )
                .show(root, |ui| self.sidebar_ui(ui));
        }

        if self.open_panel.is_some() {
            egui::Panel::right("plugin-panel")
                .default_size(380.0)
                .resizable(true)
                .frame(
                    Frame::new()
                        .fill(p.base)
                        .stroke(Stroke::new(1.0, p.border))
                        .inner_margin(Margin::symmetric(14, 6)),
                )
                .show(root, |ui| self.panel_ui(ui));
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.base))
            .show(root, |ui| {
                // the header: sidebar toggle, project, usage
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.set_height(52.0);
                    if !self.sidebar
                        && icon_button(ui, Icon::Sidebar, 32.0, "Show the sidebar").clicked()
                    {
                        self.sidebar = true;
                    }
                    ui.label(RichText::new(self.project_name()).font(medium(BODY)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(16.0);
                        if self.open_panel.is_none()
                            && !self.panels.is_empty()
                            && ui
                                .button("Plugins")
                                .on_hover_text("Show the plugins' panels on the right")
                                .clicked()
                        {
                            let pi = self
                                .last_panel
                                .clone()
                                .filter(|l| self.panels.contains(l))
                                .unwrap_or_else(|| self.panels[0].clone());
                            self.open(pi);
                        }
                        let total = self.usage.prompt_tokens + self.usage.completion_tokens;
                        if total > 0 {
                            let mut s = short_tokens(total);
                            if self.usage.money > 0.0 {
                                s += &format!(" · ${:.4}", self.usage.money);
                            }
                            ui.label(RichText::new(s).size(SECONDARY).color(p.text3));
                        }
                    });
                });

                // open files: tabs beside the chat
                if !self.files.tabs.is_empty() {
                    self.files.tabs_ui(ui, &p);
                    ui.add_space(2.0);
                }
                if self.files.active.is_some() {
                    self.files.view_ui(ui, &p);
                    return;
                }
                if self.teams_open
                    && let Some(t) = &mut self.teams
                {
                    if t.ui(ui, &p) {
                        self.teams_open = false;
                    }
                    return;
                }
                let hero = self.turns.is_empty();
                if hero {
                    self.hero_ui(ui);
                    return;
                }
                // the composer (or the approval card) sits at the bottom
                egui::Panel::bottom("composer")
                    .show_separator_line(false)
                    .frame(Frame::new().fill(p.base).inner_margin(Margin {
                        left: 0,
                        right: 0,
                        top: 4,
                        bottom: 16,
                    }))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            let w = (COLUMN + 32.0).min(ui.available_width() - 32.0);
                            ui.allocate_ui_with_layout(
                                vec2(w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    if self.confirms.is_empty() {
                                        self.composer_ui(ui, false);
                                    } else {
                                        self.approval_ui(ui);
                                    }
                                },
                            );
                        });
                    });
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            let w = COLUMN.min(ui.available_width() - 48.0);
                            ui.allocate_ui_with_layout(
                                vec2(w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(w);
                                    ui.add_space(16.0);
                                    self.banner_ui(ui);
                                    for i in 0..self.turns.len() {
                                        self.turn_ui(ui, i);
                                        ui.add_space(28.0);
                                    }
                                },
                            );
                        });
                    });
            });

        let had_settings = self.settings.is_some();
        self.settings_ui(ctx);
        if had_settings && self.settings.is_none() {
            // Settings → Account may have signed in or out
            self.login.reload();
        }
        if self.sidebar {
            self.login.panel_ui(ctx);
        }
    }
}

impl App {
    /// Paints one attachment into `rect`: a picture, or a card with an icon,
    /// the name and a caption (the first line, for pasted text).
    fn paint_card(
        &mut self,
        ui: &egui::Ui,
        ctx: &egui::Context,
        rect: Rect,
        a: &Attachment,
        small: bool,
    ) {
        let p = pal(ctx);
        let painter = ui.painter();
        if a.kind == Kind::Image {
            painter.rect_filled(rect, CornerRadius::same(14), p.card);
            if let Some(tex) = self.thumb(ctx, &a.png) {
                // cover the square, keeping the picture's proportions
                let s = tex.resolution_vec2();
                let (u, v) = if s.x > s.y {
                    ((1.0 - s.y / s.x) / 2.0, 0.0)
                } else {
                    (0.0, (1.0 - s.x / s.y) / 2.0)
                };
                egui::Image::new(&tex)
                    .uv(Rect::from_min_max(
                        Pos2::new(u, v),
                        Pos2::new(1.0 - u, 1.0 - v),
                    ))
                    .corner_radius(14)
                    .paint_at(ui, rect);
            }
            painter.rect_stroke(
                rect,
                CornerRadius::same(14),
                Stroke::new(1.0, p.border),
                StrokeKind::Inside,
            );
            return;
        }
        painter.rect(
            rect,
            CornerRadius::same(14),
            p.card,
            Stroke::new(1.0, p.border_strong),
            StrokeKind::Inside,
        );
        let icon_box = Rect::from_min_size(
            rect.left_top() + vec2(10.0, (rect.height() - 34.0) / 2.0),
            Vec2::splat(34.0),
        );
        painter.rect_filled(icon_box, CornerRadius::same(10), p.input);
        draw_icon(
            painter,
            icon_box.shrink(8.0),
            if a.kind == Kind::Text {
                Icon::Lines
            } else {
                Icon::Doc
            },
            p.text2,
        );
        let x = icon_box.right() + 10.0;
        let room = rect.right() - x - 10.0;
        let (title, sub) = if a.kind == Kind::Text {
            (a.preview(), a.caption())
        } else {
            (a.name.clone(), a.caption())
        };
        let title = truncate_to(ui, &title, room);
        let size = if small { 12.5 } else { 13.0 };
        painter.text(
            Pos2::new(x, rect.center().y - 1.0),
            Align2::LEFT_BOTTOM,
            title,
            medium(size),
            p.text,
        );
        painter.text(
            Pos2::new(x, rect.center().y + 2.0),
            Align2::LEFT_TOP,
            truncate_to(ui, &sub, room),
            FontId::proportional(11.5),
            p.text3,
        );
    }

    /// The attachments of one kind under a message: a single card, or a
    /// stack (cards peeking out behind the top one) with the count beside
    /// it; a click fans the stack out.
    fn stack_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        items: &[Attachment],
        key: (usize, usize),
    ) {
        let p = pal(ctx);
        let n = items.len();
        let open = n > 1 && *self.expanded.get(&key).unwrap_or(&false);
        let one = card_size(items[0].kind, false);
        if open {
            ui.horizontal_wrapped(|ui| {
                // the row is laid out from the right: reversed, it reads in order
                for a in items.iter().rev() {
                    let (rect, r) = ui.allocate_exact_size(one, Sense::hover());
                    self.paint_card(ui, ctx, rect, a, false);
                    r.on_hover_text(format!("{}\n{}", a.name, a.caption()));
                }
                if pill(ui, None, "Fold").clicked() {
                    self.expanded.insert(key, false);
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            let layers = (n - 1).min(2) as f32;
            let size = one + Vec2::splat(layers * STACK_OFFSET);
            let (rect, r) = ui.allocate_exact_size(size, Sense::click());
            let front = Rect::from_min_size(
                Pos2::new(rect.left(), rect.top() + layers * STACK_OFFSET),
                one,
            );
            // back to front: each card behind peeks out up and to the right
            for k in (1..=layers as usize).rev() {
                let back =
                    front.translate(vec2(k as f32 * STACK_OFFSET, -(k as f32) * STACK_OFFSET));
                self.paint_card(ui, ctx, back, &items[k], false);
                ui.painter().rect_filled(
                    back,
                    CornerRadius::same(14),
                    alpha(p.base, 0.35 + 0.15 * k as f32),
                );
                ui.painter().rect_stroke(
                    back,
                    CornerRadius::same(14),
                    Stroke::new(1.0, p.border_strong),
                    StrokeKind::Inside,
                );
            }
            self.paint_card(ui, ctx, front, &items[0], false);
            if n > 1 {
                // the count, on the stack and beside it
                let badge = Pos2::new(front.right() - 4.0, front.top() + 4.0);
                ui.painter().circle_filled(badge, 11.0, p.primary_fill);
                ui.painter().text(
                    badge,
                    Align2::CENTER_CENTER,
                    n.to_string(),
                    medium(11.5),
                    p.primary_text,
                );
                let r = r.on_hover_text("Click to show them all");
                if r.clicked() {
                    self.expanded.insert(key, true);
                }
                ui.label(
                    RichText::new(kind_word(items[0].kind, n))
                        .size(12.0)
                        .color(p.text3),
                );
            } else {
                r.on_hover_text(format!("{}\n{}", items[0].name, items[0].caption()));
            }
        });
    }

    fn sidebar_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let edge = ui.max_rect().right() + 12.0;
        ui.painter()
            .with_clip_rect(ui.ctx().content_rect())
            .line_segment(
                [
                    Pos2::new(edge - 0.5, ui.max_rect().top() - 12.0),
                    Pos2::new(edge - 0.5, ui.max_rect().bottom() + 12.0),
                ],
                Stroke::new(1.0, p.border),
            );
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("videx").font(medium(18.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Icon::Sidebar, 32.0, "Hide the sidebar").clicked() {
                    self.sidebar = false;
                }
            });
        });
        ui.add_space(10.0);
        if nav_row(ui, Icon::Plus, "New chat", "", false).clicked() {
            self.new_chat();
        }
        ui.add_space(14.0);
        ui.label(RichText::new("   Project").size(12.0).color(p.text3));
        let name = self.project_name();
        if nav_row(ui, Icon::Folder, &name, "", true)
            .on_hover_text(format!(
                "{}\nClick to open another folder",
                self.project.display()
            ))
            .clicked()
        {
            self.pick_project();
        }
        if self.project.join(crate::teams::PROJECT_FILE).is_file() {
            let unsaved = self.teams.as_ref().is_some_and(|t| t.dirty());
            let mark = if unsaved { "unsaved" } else { "" };
            if nav_row(ui, Icon::Teams, "Teams", mark, self.teams_open).clicked() {
                self.open_teams();
            }
        }
        if !self.turns.is_empty() {
            let title = self.turns[0].user.lines().next().unwrap_or("").to_string();
            let _ = nav_row(ui, Icon::Chat, &title, "", false);
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("   Tools").size(12.0).color(p.text3));
            if self.connecting {
                ui.add(egui::Spinner::new().size(12.0).color(p.text3));
            }
        });
        // the tools take what they need, up to a third; the files get the rest
        let bottom = 52.0 + if self.update_shown() { 120.0 } else { 0.0 };
        egui::ScrollArea::vertical()
            .id_salt("sidebar-tools")
            .max_height((ui.available_height() / 3.0).max(60.0))
            .show(ui, |ui| {
                for (i, s) in self.servers.clone().iter().enumerate() {
                    let trailing = if s.error.is_some() {
                        "off".to_string()
                    } else {
                        s.tools.len().to_string()
                    };
                    let key = (usize::MAX, i);
                    let open = *self.expanded.get(&key).unwrap_or(&false);
                    let r = nav_row(ui, Icon::Server, &s.name, &trailing, false);
                    // the status dot over the icon
                    let dot = Pos2::new(r.rect.left() + 26.0, r.rect.center().y + 5.0);
                    ui.painter().circle_filled(
                        dot,
                        3.5,
                        if s.error.is_some() {
                            p.error
                        } else {
                            p.success
                        },
                    );
                    ui.painter()
                        .circle_stroke(dot, 3.5, Stroke::new(1.0, p.sidebar));
                    if r.clicked() {
                        self.expanded.insert(key, !open);
                    }
                    if open {
                        Frame::new()
                            .inner_margin(Margin {
                                left: 36,
                                right: 6,
                                top: 0,
                                bottom: 6,
                            })
                            .show(ui, |ui| {
                                if let Some(e) = &s.error {
                                    ui.label(RichText::new(e).size(12.0).color(p.error));
                                }
                                for t in &s.tools {
                                    ui.label(
                                        RichText::new(t)
                                            .size(12.0)
                                            .color(p.text2)
                                            .family(FontFamily::Monospace),
                                    );
                                }
                                for l in s.stderr.iter().rev().take(6).rev() {
                                    ui.label(RichText::new(l).size(11.0).color(p.text3));
                                }
                            });
                    }
                }
                if self.servers.is_empty() && !self.connecting {
                    ui.label(
                        RichText::new("   No MCP server for this folder")
                            .size(12.0)
                            .color(p.text3),
                    );
                }
            });
        ui.add_space(14.0);
        ui.label(RichText::new("   Files").size(12.0).color(p.text3));
        ui.add_space(2.0);
        let h = (ui.available_height() - bottom).max(80.0);
        let w = ui.available_width();
        ui.allocate_ui(egui::vec2(w, h), |ui| {
            ui.set_min_height(h);
            Frame::new()
                .inner_margin(Margin {
                    left: 8,
                    right: 0,
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| self.files.tree_ui(ui, &p));
        });
        ui.add_space(8.0);
        self.update_ui(ui);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                let w = ui.available_width();
                let mut settings = false;
                ui.allocate_ui_with_layout(
                    vec2((w - 128.0).max(100.0), 36.0),
                    Layout::top_down(Align::Min),
                    |ui| settings = nav_row(ui, Icon::Gear, "Settings", "", false).clicked(),
                );
                if settings {
                    self.open_settings(Section::Models);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let crate::login::Action::OpenAccount = self.login.button_ui(ui) {
                        self.open_settings(Section::Account);
                    }
                });
            });
        });
    }

    fn hero_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let h = ui.available_height();
        ui.vertical_centered(|ui| {
            ui.add_space((h * 0.30 - 60.0).max(12.0));
            ui.label(RichText::new("What shall we build?").font(medium(28.0)));
            ui.add_space(6.0);
            let sub = if !self.cfg.ready() {
                "Choose a model in Settings to begin.".to_string()
            } else if self.connecting {
                "Connecting the tools…".into()
            } else {
                let n: usize = self.servers.iter().map(|s| s.tools.len()).sum();
                format!("{} · {} · {n} tools", self.project_name(), self.cfg.model)
            };
            ui.label(RichText::new(sub).size(SECONDARY).color(p.text3));
            ui.add_space(24.0);
            let w = (COLUMN + 32.0).min(ui.available_width() - 32.0);
            ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(w);
                self.composer_ui(ui, true);
                ui.add_space(12.0);
                self.banner_ui(ui);
            });
        });
    }

    fn banner_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let mut close = None;
        for (i, (err, text)) in self.banner.iter().enumerate() {
            Frame::new()
                .fill(if *err { alpha(p.error, 0.08) } else { p.card })
                .corner_radius(12)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if *err {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_icon(ui.painter(), r, Icon::Warning, p.error);
                        }
                        ui.add(
                            egui::Label::new(RichText::new(text).size(SECONDARY).color(if *err {
                                p.error
                            } else {
                                p.text2
                            }))
                            .wrap(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::Cross, 22.0, "").clicked() {
                                close = Some(i);
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
        if let Some(i) = close {
            self.banner.remove(i);
        }
    }

    /// The rounded input card: attachments, the text, and the toolbar.
    fn composer_ui(&mut self, ui: &mut egui::Ui, hero: bool) {
        let p = pal(ui.ctx());
        let shadow = Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: alpha(Color32::BLACK, if p.dark { 0.25 } else { 0.05 }),
        };
        Frame::new()
            .fill(p.input)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(28)
            .shadow(shadow)
            .inner_margin(Margin {
                left: 16,
                right: 12,
                top: 12,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !self.attached.is_empty() {
                    let ctx = ui.ctx().clone();
                    let mut remove = None;
                    ui.horizontal_wrapped(|ui| {
                        for i in 0..self.attached.len() {
                            let a = self.attached[i].clone();
                            let (rect, r) =
                                ui.allocate_exact_size(card_size(a.kind, true), Sense::hover());
                            self.paint_card(ui, &ctx, rect, &a, true);
                            r.on_hover_text(format!("{}\n{}", a.name, a.caption()));
                            // the remove button over the card's corner
                            let x = Rect::from_center_size(
                                rect.right_top() + vec2(-4.0, 4.0),
                                Vec2::splat(18.0),
                            );
                            let xr = ui.interact(x, ui.scope_id().with(("rm", i)), Sense::click());
                            ui.painter().circle_filled(
                                x.center(),
                                9.0,
                                if xr.hovered() { p.text } else { p.text2 },
                            );
                            draw_icon(ui.painter(), x.shrink(5.0), Icon::Cross, p.base);
                            if xr.clicked() {
                                remove = Some(i);
                            }
                        }
                    });
                    if let Some(i) = remove {
                        self.attached.remove(i);
                    }
                    ui.add_space(6.0);
                }
                let hint = if self.running {
                    "The agent is working… (Esc stops it)"
                } else {
                    "Ask videx to build, fix or test something"
                };
                let edit = egui::TextEdit::multiline(&mut self.input)
                    .frame(Frame::NONE)
                    .hint_text(RichText::new(hint).color(p.caption))
                    .desired_rows(if hero { 3 } else { 1 })
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(BODY + 1.0))
                    .return_key(Some(egui::KeyboardShortcut::new(
                        egui::Modifiers::SHIFT,
                        egui::Key::Enter,
                    )));
                let r = egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .id_salt("draft")
                    .show(ui, |ui| ui.add(edit))
                    .inner;
                if self.focus_input {
                    r.request_focus();
                    self.focus_input = false;
                }
                self.composer_focused = r.has_focus();
                if r.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift)
                {
                    self.send();
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if icon_button(
                        ui,
                        Icon::Paperclip,
                        30.0,
                        "Attach files or pictures (or drop them on the window)",
                    )
                    .clicked()
                        && let Some(paths) = rfd::FileDialog::new().pick_files()
                    {
                        for path in paths {
                            match std::fs::read(&path) {
                                Ok(b) => self.attach(path.display().to_string(), &b),
                                Err(e) => {
                                    self.banner.push((true, format!("{}: {e}", path.display())))
                                }
                            }
                        }
                    }
                    let mode_label = match self.cfg.mode() {
                        "auto" => "Full access",
                        "read" => "Read only",
                        _ => "Ask before deleting",
                    };
                    let mr = pill(ui, Some(Icon::Warning), mode_label);
                    egui::Popup::menu(&mr).show(|ui| {
                        ui.set_min_width(240.0);
                        for (m, title, desc) in [
                            (
                                "ask",
                                "Ask before deleting",
                                "Changes go ahead; deleting waits for you",
                            ),
                            ("auto", "Full access", "Nothing asks"),
                            ("read", "Read only", "Only tools that change nothing"),
                        ] {
                            let sel = self.cfg.mode() == m;
                            let r = ui.add(
                                egui::Button::selectable(
                                    sel,
                                    RichText::new(format!("{title}\n")).size(BODY),
                                )
                                .min_size(vec2(240.0, 0.0)),
                            );
                            ui.label(RichText::new(desc).size(12.0).color(p.text3));
                            if r.clicked() && !sel && !self.running {
                                self.cfg.mode = m.into();
                                let _ = Config::set_field("mode", serde_json::json!(self.cfg.mode));
                                self.start();
                            }
                        }
                    });
                    let model = if self.cfg.ready() {
                        self.cfg.model.clone()
                    } else {
                        "Choose a model".into()
                    };
                    if pill(ui, Some(Icon::Model), &model).clicked() {
                        self.open_settings(Section::Models);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (rect, r) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                        let can = (!self.input.trim().is_empty() || !self.attached.is_empty())
                            && !self.connecting;
                        let (fill, icon) = if self.running {
                            (p.primary_fill, Icon::Stop)
                        } else {
                            (if can { p.primary_fill } else { p.caption }, Icon::ArrowUp)
                        };
                        ui.painter().circle_filled(rect.center(), 17.0, fill);
                        draw_icon(ui.painter(), rect.shrink(9.0), icon, p.primary_text);
                        if r.clicked() {
                            if self.running {
                                if let Some(s) = &self.session {
                                    s.stop();
                                }
                            } else if can {
                                self.send();
                            }
                        }
                        r.on_hover_text(if self.running { "Stop" } else { "Send (Enter)" });
                    });
                });
            });
    }

    /// In place of the composer while a destructive tool waits for a yes.
    fn approval_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui.ctx());
        let Some((id, tool, args)) = self.confirms.first().cloned() else {
            return;
        };
        let mut answer = None;
        Frame::new()
            .fill(p.input)
            .stroke(Stroke::new(1.0, p.warn_border))
            .corner_radius(20)
            .shadow(Shadow {
                offset: [0, 4],
                blur: 16,
                spread: 0,
                color: alpha(Color32::BLACK, 0.06),
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                Frame::new()
                    .fill(p.warn_fill)
                    .corner_radius(CornerRadius {
                        nw: 20,
                        ne: 20,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_icon(ui.painter(), r, Icon::Warning, p.warn);
                            ui.label(
                                RichText::new("Waiting for approval")
                                    .size(SECONDARY)
                                    .color(p.warn),
                            );
                        });
                    });
                Frame::new()
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 12,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("Allow {}?", humanize(&tool).0.to_lowercase()))
                                .font(medium(15.0)),
                        );
                        ui.label(
                            RichText::new(format!(
                                "The agent wants to run {tool}, which cannot be undone from here."
                            ))
                            .size(SECONDARY)
                            .color(p.text2),
                        );
                        ui.add_space(6.0);
                        code_block(ui, &pretty(&args), 160.0, ("approval", id));
                        ui.add_space(10.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, "Allow once", true, true).clicked() {
                                answer = Some(true);
                            }
                            if button(ui, "Reject", false, true).clicked() {
                                answer = Some(false);
                            }
                        });
                    });
            });
        if let Some(a) = answer {
            self.confirms.remove(0);
            if let Some(s) = &self.session {
                s.confirm(id, a);
            }
        }
    }

    fn turn_ui(&mut self, ui: &mut egui::Ui, ti: usize) {
        let p = pal(ui.ctx());
        let ctx = ui.ctx().clone();
        // the person's message: a bubble on the right, attachments under it
        {
            const MAX_CHARS: usize = 700;
            const MAX_LINES: usize = 12;
            let more_key = (ti, usize::MAX - 10);
            let more = *self.expanded.get(&more_key).unwrap_or(&false);
            let user = self.turns[ti].user.clone();
            let long = user.chars().count() > MAX_CHARS || user.lines().count() > MAX_LINES;
            let shown = if long && !more {
                let mut cut: String = user.lines().take(MAX_LINES).collect::<Vec<_>>().join("\n");
                if cut.chars().count() > MAX_CHARS {
                    cut = cut.chars().take(MAX_CHARS).collect();
                }
                cut.trim_end().to_string() + "…"
            } else {
                user.clone()
            };
            let mut toggle = false;
            if !user.is_empty() {
                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                    let max = ui.available_width() * 0.72;
                    Frame::new()
                        .fill(p.bubble)
                        .corner_radius(18)
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            // as wide as the text (left-aligned inside), never wider than max
                            let w = ui
                                .painter()
                                .layout(
                                    shown.clone(),
                                    FontId::proportional(BODY + 1.0),
                                    p.text,
                                    max,
                                )
                                .size()
                                .x
                                .max(if long { 150.0 } else { 0.0 })
                                .min(max);
                            ui.set_width(w);
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&shown).size(BODY + 1.0))
                                        .selectable(true)
                                        .wrap(),
                                );
                                if long {
                                    let label = if more {
                                        "Show less".to_string()
                                    } else {
                                        format!("Show more · {} lines", user.lines().count())
                                    };
                                    if ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new(label).size(12.0).color(p.accent),
                                            )
                                            .sense(Sense::click()),
                                        )
                                        .clicked()
                                    {
                                        toggle = true;
                                    }
                                }
                            });
                        });
                });
            }
            if toggle {
                self.expanded.insert(more_key, !more);
            }
            let atts = self.turns[ti].atts.clone();
            if !atts.is_empty() {
                ui.add_space(6.0);
                for (k, kind) in [Kind::Image, Kind::File, Kind::Text]
                    .into_iter()
                    .enumerate()
                {
                    let group: Vec<Attachment> =
                        atts.iter().filter(|a| a.kind == kind).cloned().collect();
                    if group.is_empty() {
                        continue;
                    }
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        self.stack_ui(ui, &ctx, &group, (ti, usize::MAX - 20 - k));
                    });
                    ui.add_space(4.0);
                }
            }
        }
        ui.add_space(14.0);

        let answer = self.turns[ti].answer_index();
        let running = self.turns[ti].took.is_none();
        let process = self.turns[ti].steps.len() - answer.map(|_| 1).unwrap_or(0);
        let open = self.turns[ti].open.unwrap_or(running);

        // the status line: "Working… 4s" / "Done in 12s"
        if process > 0 || running {
            let t = &self.turns[ti];
            let label = match (&t.took, &t.error) {
                (None, _) => format!("Working… {}", duration(t.start.elapsed())),
                (Some(d), None) => format!("Done in {}", duration(*d)),
                (Some(_), Some(e)) if e == crate::llm::CANCELLED => "Stopped".to_string(),
                (Some(d), Some(_)) => format!("Failed after {}", duration(*d)),
            };
            let (rect, r) =
                ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            let color = if r.hovered() { p.text } else { p.text3 };
            let mut x = rect.left();
            if running {
                egui::Spinner::new().size(14.0).color(p.text3).paint_at(
                    ui,
                    Rect::from_min_size(Pos2::new(x, rect.center().y - 7.0), Vec2::splat(14.0)),
                );
                x += 22.0;
                ctx.request_repaint_after(Duration::from_millis(500));
            }
            let g = ui
                .painter()
                .layout_no_wrap(label, FontId::proportional(SECONDARY), color);
            let gw = g.size().x;
            ui.painter()
                .galley(Pos2::new(x, rect.center().y - g.size().y / 2.0), g, color);
            if process > 0 {
                let ir = Rect::from_min_size(
                    Pos2::new(x + gw + 4.0, rect.center().y - 7.0),
                    Vec2::splat(14.0),
                );
                draw_icon(
                    ui.painter(),
                    ir,
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    color,
                );
            }
            if r.clicked() && process > 0 {
                self.turns[ti].open = Some(!open);
            }
        }

        if open {
            for si in 0..self.turns[ti].steps.len() {
                if Some(si) == answer {
                    continue;
                }
                self.step_ui(ui, ti, si, &ctx);
            }
        }

        if let Some(ai) = answer
            && let Step::Text(t) = &self.turns[ti].steps[ai]
            && !crate::llm::strip_dsml(t).trim().is_empty()
        {
            let t = crate::llm::strip_dsml(t);
            ui.add_space(6.0);
            crate::markdown::show(ui, t.trim(), BODY + 1.0, p.text, &p);
        }
        if !open {
            // notices (limits, saves, missing tools) stay visible when folded
            for st in &self.turns[ti].steps {
                if let Step::Notice(n) = st {
                    ui.add_space(4.0);
                    ui.label(RichText::new(n).size(12.0).color(p.text3));
                }
            }
        }
        let t = &self.turns[ti];
        if let Some(e) = &t.error
            && e != crate::llm::CANCELLED
        {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(SECONDARY).color(p.error));
        }
        // the footer: copy, usage, time
        if t.took.is_some() {
            ui.add_space(4.0);
            let copy = answer.and_then(|i| {
                if let Step::Text(s) = &t.steps[i] {
                    Some(crate::llm::strip_dsml(s))
                } else {
                    None
                }
            });
            let tokens = t.tokens;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if let Some(text) = copy
                    && icon_button(ui, Icon::Copy, 28.0, "Copy").clicked()
                {
                    ui.ctx().copy_text(text.trim().to_string());
                }
                if tokens > 0 {
                    ui.label(
                        RichText::new(short_tokens(tokens))
                            .size(12.0)
                            .color(p.text3),
                    );
                }
            });
        }
    }

    fn step_ui(&mut self, ui: &mut egui::Ui, ti: usize, si: usize, ctx: &egui::Context) {
        let p = pal(ctx);
        let key = (ti, si);
        let open = *self.expanded.get(&key).unwrap_or(&false);
        match &self.turns[ti].steps[si] {
            Step::Text(t) => {
                let t = crate::llm::strip_dsml(t);
                if t.trim().is_empty() {
                    return;
                }
                ui.add_space(4.0);
                crate::markdown::show(ui, t.trim(), BODY, p.text2, &p);
                ui.add_space(4.0);
            }
            Step::Notice(t) => {
                ui.label(RichText::new(t).size(12.0).color(p.text3));
            }
            Step::Thinking(t) => {
                let summary = t.split_whitespace().collect::<Vec<_>>().join(" ");
                if row(ui, Lead::Chevron, "Thinking", &summary, "", open).clicked() {
                    self.expanded.insert(key, !open);
                }
                if open {
                    Frame::new()
                        .inner_margin(Margin {
                            left: 22,
                            right: 0,
                            top: 2,
                            bottom: 6,
                        })
                        .show(ui, |ui| {
                            let r = ui.add(
                                egui::Label::new(
                                    RichText::new(t.trim()).size(SECONDARY).color(p.text3),
                                )
                                .selectable(true)
                                .wrap(),
                            );
                            ui.painter().line_segment(
                                [
                                    Pos2::new(r.rect.left() - 12.0, r.rect.top()),
                                    Pos2::new(r.rect.left() - 12.0, r.rect.bottom()),
                                ],
                                Stroke::new(1.0, p.border),
                            );
                        });
                }
            }
            Step::Tool { name, args, result } => {
                let (verb, target) = humanize(name);
                let summary = summarize_args(args, target);
                let lead = match result {
                    None => Lead::Running,
                    Some((_, true, _)) => Lead::Failed,
                    Some(_) => Lead::Ok,
                };
                let extra = match result {
                    Some((text, false, imgs)) if !imgs.is_empty() => format!(
                        "{} picture{}",
                        imgs.len(),
                        if imgs.len() > 1 { "s" } else { "" }
                    ),
                    Some((text, true, _)) => {
                        text.lines().next().unwrap_or("").chars().take(60).collect()
                    }
                    _ => String::new(),
                };
                let has_images = matches!(result, Some((_, _, imgs)) if !imgs.is_empty());
                let open = self.expanded.get(&key).copied().unwrap_or(has_images);
                if row(ui, lead, &verb, &summary, &extra, open).clicked() {
                    self.expanded.insert(key, !open);
                }
                if open {
                    let (args, result) = (args.clone(), result.clone());
                    Frame::new()
                        .inner_margin(Margin {
                            left: 22,
                            right: 0,
                            top: 2,
                            bottom: 8,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if !args.is_empty() && args != "{}" {
                                code_block(ui, &pretty(&args), 140.0, ("args", ti * 10000 + si));
                            }
                            if let Some((text, is_error, images)) = result {
                                ui.add_space(4.0);
                                let shown = if text.len() > 6000 {
                                    format!(
                                        "{}…",
                                        &text[..text
                                            .char_indices()
                                            .nth(6000)
                                            .map(|c| c.0)
                                            .unwrap_or(text.len())]
                                    )
                                } else {
                                    text
                                };
                                if is_error {
                                    ui.label(
                                        RichText::new(shown)
                                            .size(12.5)
                                            .color(p.error)
                                            .family(FontFamily::Monospace),
                                    );
                                } else {
                                    code_block(ui, &shown, 220.0, ("out", ti * 10000 + si));
                                }
                                for (k, png) in images.iter().enumerate() {
                                    if let Some(tex) = self.texture(ctx, (ti, si, k), png) {
                                        let size = tex.resolution_vec2();
                                        let scale = (ui.available_width() / size.x)
                                            .min(4.0)
                                            .min(460.0 / size.y.max(1.0));
                                        ui.add_space(4.0);
                                        Frame::new()
                                            .stroke(Stroke::new(1.0, p.border))
                                            .corner_radius(12)
                                            .inner_margin(0)
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Image::new(&tex)
                                                        .fit_to_exact_size(size * scale.max(0.1))
                                                        .corner_radius(12),
                                                );
                                            });
                                    }
                                }
                            }
                        });
                }
            }
        }
    }

    fn settings_ui(&mut self, ctx: &egui::Context) {
        let p = pal(ctx);
        let Some(st) = &mut self.settings else { return };
        if let Some(rx) = &st.test
            && let Ok(r) = rx.try_recv()
        {
            st.test_result = match r {
                Ok(()) => "Works".into(),
                Err(e) => e,
            };
            st.test = None;
        }
        let mut close = false;
        let mut apply = false;
        let screen = ctx.content_rect();
        let size = vec2(
            860.0_f32.min(screen.width() - 40.0),
            620.0_f32.min(screen.height() - 40.0),
        );
        let modal = egui::Modal::new(egui::Id::unique("videx-settings"))
            .backdrop_color(alpha(Color32::BLACK, if p.dark { 0.5 } else { 0.24 }))
            .frame(
                Frame::new()
                    .fill(p.base)
                    .corner_radius(28)
                    .stroke(Stroke::new(1.0, p.border))
                    .inner_margin(0),
            )
            .show(ctx, |ui| {
                ui.set_width(size.x);
                ui.set_height(size.y);
                ui.horizontal_top(|ui| {
                    // the section list
                    ui.allocate_ui_with_layout(
                        vec2(220.0, size.y),
                        Layout::top_down(Align::Min),
                        |ui| {
                            Frame::new()
                                .inner_margin(Margin {
                                    left: 16,
                                    right: 8,
                                    top: 24,
                                    bottom: 16,
                                })
                                .show(ui, |ui| {
                                    ui.set_width(196.0);
                                    ui.label(RichText::new("  Settings").font(medium(20.0)));
                                    ui.add_space(20.0);
                                    for (s, icon, label) in [
                                        (Section::Account, Icon::User, "Account"),
                                        (Section::Models, Icon::Model, "Models"),
                                        (Section::Plugins, Icon::Doc, "Plugins"),
                                        (Section::Servers, Icon::Server, "MCP servers"),
                                        (Section::General, Icon::Gear, "General"),
                                    ] {
                                        if nav_row(ui, icon, label, "", st.section == s).clicked() {
                                            st.section = s;
                                        }
                                    }
                                });
                        },
                    );
                    // the section
                    ui.allocate_ui_with_layout(
                        vec2(size.x - 220.0, size.y),
                        Layout::top_down(Align::Min),
                        |ui| {
                            Frame::new()
                                .inner_margin(Margin {
                                    left: 8,
                                    right: 24,
                                    top: 20,
                                    bottom: 16,
                                })
                                .show(ui, |ui| {
                                    ui.set_width(size.x - 252.0);
                                    ui.horizontal(|ui| {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if icon_button(ui, Icon::Cross, 32.0, "Close")
                                                    .clicked()
                                                {
                                                    close = true;
                                                }
                                                if button(
                                                    ui,
                                                    "Open configuration file",
                                                    false,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    let _ = std::process::Command::new("xdg-open")
                                                        .arg(config::config_path())
                                                        .spawn();
                                                }
                                            },
                                        );
                                    });
                                    let footer = 56.0;
                                    egui::ScrollArea::vertical()
                                        .max_height(ui.available_height() - footer)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| match st.section {
                                            Section::Account => account_section(ui, st),
                                            Section::Models => models_section(ui, st),
                                            Section::Plugins => {
                                                plugins_section(ui, st, &self.project)
                                            }
                                            Section::Servers => servers_section(ui, st),
                                            Section::General => general_section(ui, st),
                                        });
                                    ui.add_space(12.0);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if button(ui, "Apply", true, true).clicked() {
                                            apply = true;
                                        }
                                        if button(ui, "Cancel", false, true).clicked() {
                                            close = true;
                                        }
                                        ui.label(
                                            RichText::new(
                                                config::config_path().display().to_string(),
                                            )
                                            .size(12.0)
                                            .color(p.text3),
                                        );
                                    });
                                });
                        },
                    );
                });
            });
        if modal.should_close() {
            close = true;
        }
        if apply {
            let mut cfg = st.cfg.clone();
            cfg.servers = Some(
                st.servers
                    .iter()
                    .map(|d| {
                        let mut s = d.s.clone();
                        s.args = d.args.split_whitespace().map(String::from).collect();
                        s.preload = d
                            .preload
                            .split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect();
                        s
                    })
                    .collect(),
            );
            if !cfg.api_key.is_empty() && cfg.api_key != self.cfg.api_key {
                cfg.key_from_env = false;
            }
            let open = st.plugins.open.take();
            match cfg.save() {
                Ok(()) => {
                    apply_theme(ctx, &cfg.theme);
                    self.cfg = cfg;
                    self.settings = None;
                    if let Some(dir) = open {
                        self.project = dir;
                        self.new_chat();
                    }
                    self.start();
                }
                Err(e) => st.test_result = format!("Not saved: {e}"),
            }
        } else if close {
            let open = st.plugins.open.take();
            let changed = st.plugins.changed;
            self.settings = None;
            if let Some(dir) = open {
                self.project = dir;
                self.new_chat();
                self.start();
            } else if changed {
                self.start();
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Lead {
    Chevron,
    Running,
    Ok,
    Failed,
}

const STACK_OFFSET: f32 = 7.0;

/// The size of one attachment card (small: in the input).
fn card_size(kind: Kind, small: bool) -> Vec2 {
    match (kind, small) {
        (Kind::Image, false) => Vec2::splat(96.0),
        (Kind::Image, true) => Vec2::splat(60.0),
        (_, false) => vec2(220.0, 58.0),
        (_, true) => vec2(190.0, 52.0),
    }
}

fn kind_word(kind: Kind, n: usize) -> String {
    let w = match (kind, n) {
        (Kind::Image, 1) => "photo",
        (Kind::Image, _) => "photos",
        (Kind::File, 1) => "file",
        (Kind::File, _) => "files",
        (Kind::Text, 1) => "text",
        (Kind::Text, _) => "texts",
    };
    format!("{n} {w}")
}

/// One process row: [lead 16] title · summary (+ a trailing note).
fn row(
    ui: &mut egui::Ui,
    lead: Lead,
    title: &str,
    summary: &str,
    extra: &str,
    open: bool,
) -> Response {
    let p = pal(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if r.hovered() {
        ui.painter()
            .rect_filled(rect.expand2(vec2(6.0, 0.0)), CornerRadius::same(8), p.hover);
    }
    let ir = Rect::from_min_size(
        Pos2::new(rect.left(), rect.center().y - 8.0),
        Vec2::splat(16.0),
    );
    match lead {
        Lead::Running => egui::Spinner::new()
            .size(13.0)
            .color(p.text3)
            .paint_at(ui, ir.shrink(1.5)),
        Lead::Ok => draw_icon(ui.painter(), ir.shrink(1.0), Icon::Check, p.text3),
        Lead::Failed => draw_icon(ui.painter(), ir.shrink(2.0), Icon::Cross, p.error),
        Lead::Chevron => draw_icon(
            ui.painter(),
            ir.shrink(1.0),
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            p.text3,
        ),
    }
    let color = if r.hovered() || open { p.text } else { p.text2 };
    let mut x = rect.left() + 22.0;
    let tg = ui
        .painter()
        .layout_no_wrap(title.to_string(), FontId::proportional(SECONDARY), color);
    let tw = tg.size().x;
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - tg.size().y / 2.0), tg, color);
    x += tw;
    let right_reserve = if extra.is_empty() { 8.0 } else { 160.0 };
    if !summary.is_empty() {
        ui.painter()
            .circle_filled(Pos2::new(x + 9.0, rect.center().y), 1.2, p.caption);
        x += 18.0;
        let room = (rect.right() - right_reserve - x).max(20.0);
        let text = truncate_to(ui, summary, room);
        let g = ui
            .painter()
            .layout_no_wrap(text, FontId::proportional(SECONDARY), p.text3);
        ui.painter()
            .galley(Pos2::new(x, rect.center().y - g.size().y / 2.0), g, p.text3);
    }
    if !extra.is_empty() {
        let text = truncate_to(ui, extra, 150.0);
        ui.painter().text(
            Pos2::new(rect.right() - 4.0, rect.center().y),
            Align2::RIGHT_CENTER,
            text,
            FontId::monospace(11.5),
            p.caption,
        );
    }
    r
}

pub(crate) fn truncate_to(ui: &egui::Ui, s: &str, width: f32) -> String {
    let font = FontId::proportional(SECONDARY);
    let fits = |t: &str| {
        ui.painter()
            .layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
            <= width
    };
    if fits(s) {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = chars[..mid].iter().collect::<String>() + "…";
        if fits(&t) { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

fn code_block(
    ui: &mut egui::Ui,
    text: &str,
    max_height: f32,
    id: impl std::hash::Hash + std::fmt::Debug,
) {
    let p = pal(ui.ctx());
    Frame::new()
        .fill(p.code)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(max_height)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(text)
                                .family(FontFamily::Monospace)
                                .size(12.5)
                                .color(p.text2),
                        )
                        .selectable(true)
                        .wrap(),
                    );
                });
        });
}

/// A tool's name as a verb (and which argument names its target).
fn humanize(name: &str) -> (String, &'static str) {
    let known: &[(&str, &str, &str)] = &[
        ("read_file", "Read", "path"),
        ("write_file", "Write", "path"),
        ("edit_file", "Edit", "path"),
        ("delete_file", "Delete", "path"),
        ("move_file", "Move", "from"),
        ("list_files", "List files", "path"),
        ("search_text", "Search", "text"),
        ("check_project", "Check project", ""),
        ("playtest", "Playtest", ""),
        ("run_command", "Run command", "command"),
        ("bash", "Run command", "command"),
    ];
    if let Some((_, v, t)) = known.iter().find(|(n, _, _)| *n == name) {
        return (v.to_string(), t);
    }
    let mut words = name.split(['_', '-']).filter(|w| !w.is_empty());
    let mut out = words.next().map(|w| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    });
    for w in words {
        out = Some(out.unwrap_or_default() + " " + w);
    }
    (out.unwrap_or_else(|| name.to_string()), "")
}

/// What a row says after the verb: the target, else the arguments in brief.
fn summarize_args(args: &str, target: &str) -> String {
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(args) else {
        return args.chars().take(120).collect();
    };
    for k in [
        target, "path", "file", "name", "scene", "image", "song", "query", "text", "command",
    ] {
        if k.is_empty() {
            continue;
        }
        if let Some(v) = m.get(k).and_then(|v| v.as_str()) {
            return v.lines().next().unwrap_or("").to_string();
        }
    }
    m.iter()
        .map(|(k, v)| {
            let v = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            format!("{k}: {}", v.chars().take(40).collect::<String>())
        })
        .collect::<Vec<_>>()
        .join("  ")
}

fn pretty(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| json.to_string())
}

// ---------------------------------------------------------------------------
// Settings sections: a title, a description, and cards of fields.

fn section_title(ui: &mut egui::Ui, title: &str, desc: &str) {
    let p = pal(ui.ctx());
    ui.label(RichText::new(title).font(medium(20.0)));
    ui.add_space(2.0);
    ui.label(RichText::new(desc).size(BODY).color(p.text3));
    ui.add_space(16.0);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = pal(ui.ctx());
    Frame::new()
        .fill(p.card)
        .corner_radius(20)
        .inner_margin(Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    ui.add_space(14.0);
}

fn field_label(ui: &mut egui::Ui, label: &str) {
    let p = pal(ui.ctx());
    ui.add_space(4.0);
    ui.label(RichText::new(label).size(SECONDARY).color(p.text2));
}

fn input(ui: &mut egui::Ui, value: &mut String, hint: &str, password: bool) -> Response {
    let p = pal(ui.ctx());
    Frame::new()
        .fill(p.input)
        .stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .frame(Frame::NONE)
                    .password(password)
                    .desired_width(f32::INFINITY)
                    .hint_text(RichText::new(hint).color(p.caption)),
            )
        })
        .inner
}

fn models_section(ui: &mut egui::Ui, st: &mut Settings) {
    let p = pal(ui.ctx());
    section_title(
        ui,
        "Models",
        "Choose the AI service and the model the agent thinks with.",
    );
    let c = &mut st.cfg;
    card(ui, |ui| {
        let preset = config::find_preset(&c.preset);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(preset.map(|p| p.name).unwrap_or("OpenAI-compatible"))
                    .font(medium(16.0)),
            );
            ui.label(
                RichText::new(if c.preset.is_empty() {
                    "custom"
                } else {
                    c.preset.as_str()
                })
                .size(BODY)
                .color(p.text3),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = pill(ui, None, "Service");
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(260.0);
                    for pr in config::PRESETS {
                        if ui.selectable_label(c.preset == pr.id, pr.name).clicked() {
                            c.api_key.clear();
                            c.api_key_env.clear();
                            let _ = c.use_preset(pr.id, "");
                        }
                    }
                    if ui
                        .selectable_label(c.preset.is_empty(), "Another OpenAI-compatible service")
                        .clicked()
                    {
                        c.preset.clear();
                        c.extra.clear();
                    }
                });
            });
        });
        ui.add_space(8.0);
        field_label(ui, "API key");
        let env = if c.api_key_env.is_empty() {
            String::new()
        } else {
            format!("Leave blank to use env as auth ({})", c.api_key_env)
        };
        input(ui, &mut c.api_key, &env, true);
        if c.api_key.is_empty()
            && !c.api_key_env.is_empty()
            && std::env::var(&c.api_key_env).is_err()
        {
            ui.label(
                RichText::new(format!(
                    "Env var not detected. Enter an API key, or configure {} in your env.",
                    c.api_key_env
                ))
                .size(SECONDARY)
                .color(p.warn),
            );
        }
        if let Some(pr) = preset {
            ui.label(
                RichText::new(format!("{} The key is made at {}", pr.note, pr.key_page))
                    .size(12.0)
                    .color(p.text3),
            );
        }
        ui.add_space(8.0);
        ui.separator();
        ui.label(RichText::new("Models").font(medium(BODY)));
        ui.add_space(4.0);
        if let Some(pr) = preset {
            for m in pr.models {
                let sel = c.model == m.id;
                let (rect, r) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(14),
                    if r.hovered() { p.hover } else { p.input },
                    Stroke::new(
                        if sel { 1.5 } else { 1.0 },
                        if sel { p.text3 } else { p.border_strong },
                    ),
                    StrokeKind::Inside,
                );
                let g = ui.painter().layout_no_wrap(
                    m.id.to_string(),
                    FontId::proportional(BODY + 1.0),
                    p.text,
                );
                let w = g.size().x;
                ui.painter().galley(
                    Pos2::new(rect.left() + 20.0, rect.center().y - g.size().y / 2.0),
                    g,
                    p.text,
                );
                ui.painter().text(
                    Pos2::new(rect.left() + 32.0 + w, rect.center().y),
                    Align2::LEFT_CENTER,
                    m.label,
                    FontId::proportional(SECONDARY),
                    p.text3,
                );
                if sel {
                    draw_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(rect.right() - 24.0, rect.center().y),
                            Vec2::splat(16.0),
                        ),
                        Icon::Check,
                        p.text,
                    );
                }
                if r.clicked() {
                    let key = (c.api_key.clone(), c.api_key_env.clone());
                    let _ = c.use_preset(pr.id, m.id);
                    (c.api_key, c.api_key_env) = key;
                }
                ui.add_space(4.0);
            }
        } else {
            field_label(ui, "Address");
            input(
                ui,
                &mut c.base_url,
                "https://api.openai.com/v1, http://localhost:11434/v1",
                false,
            );
            field_label(ui, "Model");
            input(ui, &mut c.model, "the model's id", false);
            field_label(ui, "Key variable");
            input(ui, &mut c.api_key_env, "OPENAI_API_KEY", false);
        }
        ui.add_space(6.0);
        ui.checkbox(
            &mut c.vision,
            RichText::new("The model sees images").size(SECONDARY),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if st.test.is_none() && button(ui, "Test", false, c.ready()).clicked() {
                let (tx, rx) = channel();
                let cfg = c.clone();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::agent::test_config(&cfg));
                    ctx.request_repaint();
                });
                st.test = Some(rx);
                st.test_result = "Checking…".into();
            }
            let color = if st.test_result == "Works" {
                p.success
            } else if st.test_result == "Checking…" {
                p.text3
            } else {
                p.error
            };
            ui.label(RichText::new(&st.test_result).size(SECONDARY).color(color));
        });
    });
}

fn servers_section(ui: &mut egui::Ui, st: &mut Settings) {
    let p = pal(ui.ctx());
    section_title(
        ui,
        "MCP servers",
        "Where the agent's tools come from: programs over stdio, or HTTP addresses.",
    );
    let mut remove = None;
    for (i, d) in st.servers.iter_mut().enumerate() {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.s.enabled, "");
                ui.label(RichText::new(&d.s.name).font(medium(16.0)));
                let kind = if !d.s.url.is_empty() { "http" } else { "stdio" };
                ui.label(RichText::new(kind).size(BODY).color(p.text3));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(
                        ui,
                        if d.open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        28.0,
                        "",
                    )
                    .clicked()
                    {
                        d.open = !d.open;
                    }
                    if icon_button(ui, Icon::Cross, 28.0, "Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
            if d.open {
                field_label(ui, "Name");
                input(ui, &mut d.s.name, "", false);
                field_label(ui, "Command (stdio)");
                input(ui, &mut d.s.command, "videx", false);
                field_label(ui, "Arguments");
                input(ui, &mut d.args, "-C {project} mcp", false);
                field_label(ui, "Or URL (streamable HTTP)");
                input(ui, &mut d.s.url, "http://127.0.0.1:7802/mcp", false);
                field_label(ui, "Token file");
                input(ui, &mut d.s.token_file, "{config}/vide/mcp-token", false);
                field_label(ui, "Only when the project has");
                input(ui, &mut d.s.when_file, "project.vide.json", false);
                field_label(ui, "Read into the instructions");
                input(ui, &mut d.preload, "vide://guide", false);
            } else {
                let what = if d.s.url.is_empty() {
                    format!("{} {}", d.s.command, d.args)
                } else {
                    d.s.url.clone()
                };
                ui.label(
                    RichText::new(what)
                        .size(SECONDARY)
                        .color(p.text3)
                        .family(FontFamily::Monospace),
                );
            }
        });
    }
    if let Some(i) = remove {
        st.servers.remove(i);
    }
    ui.horizontal(|ui| {
        if button(ui, "+ Add server", false, true).clicked() {
            st.servers.push(ServerDraft {
                s: ServerConfig {
                    name: "new".into(),
                    enabled: true,
                    ..Default::default()
                },
                args: String::new(),
                preload: String::new(),
                open: true,
            });
        }
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new("{project} is the project folder, {config} the config folder. ViDE's panels come from the vide-dev plugin (Plugins).")
            .size(12.0)
            .color(p.text3),
    );
}

fn plugins_section(ui: &mut egui::Ui, st: &mut Settings, project: &std::path::Path) {
    let p = pal(ui.ctx());
    section_title(
        ui,
        "Plugins",
        "Tools for the agent and panels for this window. ViDE is the vide-dev plugin.",
    );
    let pl = &mut st.plugins;
    if let Some(rx) = &pl.working
        && let Ok(r) = rx.try_recv()
    {
        pl.working = None;
        pl.message = Some(match r {
            Ok(m) => (false, m),
            Err(e) => (true, e),
        });
        let (list, errors) = plugins::discover(project);
        pl.list = list;
        pl.errors = errors;
        pl.changed = true;
    }
    let mut remove = None;
    for (i, plug) in pl.list.iter().enumerate() {
        let m = &plug.manifest;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let mut on = !st.cfg.disabled_plugins.contains(&m.id);
                if ui.checkbox(&mut on, "").changed() {
                    st.cfg.disabled_plugins.retain(|d| d != &m.id);
                    if !on {
                        st.cfg.disabled_plugins.push(m.id.clone());
                    }
                }
                ui.label(RichText::new(plug.label()).font(medium(16.0)));
                ui.label(RichText::new(&m.version).size(BODY).color(p.text3));
                let origin = match plug.origin {
                    Origin::Builtin => "built in",
                    Origin::Installed => "installed",
                    Origin::Dev => "this folder",
                };
                ui.label(RichText::new(origin).size(12.0).color(p.accent));
                if plug.origin == Origin::Installed {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Cross, 28.0, "Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if !m.description.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&m.description).size(SECONDARY).color(p.text2))
                        .wrap(),
                );
            }
            if !m.permissions.is_empty() {
                ui.label(
                    RichText::new(format!("Asks for: {}", m.permissions.join(", ")))
                        .size(12.0)
                        .color(p.text3),
                );
            }
        });
    }
    if let Some(i) = remove {
        let id = pl.list[i].manifest.id.clone();
        pl.message = Some(match plugins::remove(&id) {
            Ok(()) => (false, format!("Removed {id}")),
            Err(e) => (true, e),
        });
        pl.list.remove(i);
        pl.changed = true;
    }
    for e in &pl.errors {
        ui.label(RichText::new(e).size(12.0).color(p.error));
    }

    // installing: pick a folder, read what it asks for, then yes
    if let Some((dir, m)) = pl.pending.clone() {
        card(ui, |ui| {
            ui.label(RichText::new(format!("Install {} {}?", m.id, m.version)).font(medium(BODY)));
            ui.label(
                RichText::new(dir.display().to_string())
                    .size(12.0)
                    .color(p.text3),
            );
            if !m.description.is_empty() {
                ui.label(RichText::new(&m.description).size(SECONDARY));
            }
            ui.label(
                RichText::new(format!(
                    "It runs as a program with your rights. It asks for: {}.{}",
                    if m.permissions.is_empty() {
                        "nothing".to_string()
                    } else {
                        m.permissions.join(", ")
                    },
                    if m.build.is_empty() {
                        String::new()
                    } else {
                        format!(" It is built with: {}.", m.build.join(" "))
                    }
                ))
                .size(SECONDARY)
                .color(p.warn),
            );
            ui.horizontal(|ui| {
                if button(ui, "Install", true, pl.working.is_none()).clicked() {
                    let (tx, rx) = channel();
                    let src = dir.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(
                            plugins::install(&src).map(|p| format!("Installed {}", p.manifest.id)),
                        );
                    });
                    pl.working = Some(rx);
                    pl.pending = None;
                }
                if button(ui, "Cancel", false, true).clicked() {
                    pl.pending = None;
                }
            });
        });
    }
    ui.horizontal(|ui| {
        if button(ui, "Install from a folder…", false, pl.working.is_none()).clicked()
            && let Some(d) = rfd::FileDialog::new().pick_folder()
        {
            match plugins::read_manifest(&d) {
                Ok(m) => pl.pending = Some((d, m)),
                Err(e) => pl.message = Some((true, e)),
            }
        }
        if button(ui, "Open the plugins folder", false, true).clicked() {
            let d = plugins::plugins_dir();
            let _ = std::fs::create_dir_all(&d);
            let _ = std::process::Command::new("xdg-open").arg(d).spawn();
        }
        if pl.working.is_some() {
            ui.add(egui::Spinner::new().size(14.0));
        }
    });
    ui.add_space(8.0);
    card(ui, |ui| {
        ui.label(RichText::new("Make a plugin with videx").font(medium(BODY)));
        ui.label(
            RichText::new("A Go plugin with a tool and a panel. videx opens it, and the agent can change it, build it and you press Reload.")
                .size(SECONDARY)
                .color(p.text2),
        );
        ui.horizontal(|ui| {
            input(ui, &mut pl.new_id, "my-plugin", false);
        });
        let ok = plugins::check(&plugins::Manifest {
            id: pl.new_id.clone(),
            version: "0.1.0".into(),
            command: "x".into(),
            ..Default::default()
        })
        .is_ok();
        if button(ui, "Make it in a folder…", true, ok).clicked()
            && let Some(parent) = rfd::FileDialog::new().pick_folder()
        {
            match plugins::scaffold(&parent, &pl.new_id) {
                Ok(dir) => {
                    pl.message = Some((
                        false,
                        format!("Made {}: close the settings to open it", dir.display()),
                    ));
                    pl.open = Some(dir);
                }
                Err(e) => pl.message = Some((true, e)),
            }
        }
    });
    if let Some((err, m)) = &pl.message {
        ui.label(
            RichText::new(m)
                .size(SECONDARY)
                .color(if *err { p.error } else { p.success }),
        );
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new("videx-store (signed plugins, paid ones through ViDe Pay) comes later.")
            .size(12.0)
            .color(p.text3),
    );
}

fn account_section(ui: &mut egui::Ui, st: &mut Settings) {
    let p = pal(ui.ctx());
    section_title(
        ui,
        "ViDE account",
        "Sign in with Telegram. The account is made the first time and is bound to your Telegram; there is no password.",
    );
    let a = &mut st.account;
    a.poll();
    let ctx = ui.ctx().clone();
    let busy = a.job.is_some();
    card(ui, |ui| {
        match &a.saved {
            Some(s) => {
                let acc = &s.account;
                ui.label(RichText::new(acc.label()).font(medium(BODY)));
                ui.add_space(4.0);
                egui::Grid::new("account")
                    .num_columns(2)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        let row = |ui: &mut egui::Ui, k: &str, v: String| {
                            ui.label(RichText::new(k).size(SECONDARY).color(p.text2));
                            ui.label(RichText::new(v).size(SECONDARY));
                            ui.end_row();
                        };
                        row(ui, "ViDE account", acc.id.clone());
                        row(
                            ui,
                            "Telegram",
                            if acc.telegram.username.is_empty() {
                                format!("id {}", acc.telegram.id)
                            } else {
                                format!("@{} · id {}", acc.telegram.username, acc.telegram.id)
                            },
                        );
                        row(ui, "Server", s.server.clone());
                    });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if button(ui, "Sign out", false, !busy).clicked() {
                        a.logout(&ctx);
                    }
                });
            }
            None => {
                ui.label(RichText::new("Not signed in").font(medium(BODY)));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "The browser opens Telegram's page; confirm there, and videx is signed in.",
                    )
                    .size(SECONDARY)
                    .color(p.text3),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if a.url.is_some() {
                        ui.spinner();
                        ui.label(RichText::new("Waiting for the browser…").size(SECONDARY));
                        if button(ui, "Open again", false, true).clicked()
                            && let Some(u) = &a.url
                        {
                            let _ = account::open_browser(u);
                        }
                        if button(ui, "Cancel", false, true).clicked()
                            && let Some((_, c)) = &a.job
                        {
                            c.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    } else if button(ui, "Sign in with Telegram", true, !busy).clicked() {
                        a.login(&ctx);
                    }
                });
                if let Some(u) = &a.url {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("If no browser opened: {u}"))
                            .size(12.0)
                            .color(p.text3),
                    );
                }
            }
        }
        if let Some((err, m)) = &a.message {
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(RichText::new(m).size(SECONDARY).color(if *err {
                    p.error
                } else {
                    p.text2
                }))
                .wrap(),
            );
        }
    });
}

fn general_section(ui: &mut egui::Ui, st: &mut Settings) {
    section_title(
        ui,
        "General",
        "The look, limits of a request and of the session, and words the agent always reads.",
    );
    let c = &mut st.cfg;
    card(ui, |ui| {
        ui.label(RichText::new("Appearance").font(medium(BODY)));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (v, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
                let cur = if c.theme.is_empty() {
                    "system"
                } else {
                    c.theme.as_str()
                };
                if button(ui, label, cur == v, true).clicked() {
                    c.theme = if v == "system" {
                        String::new()
                    } else {
                        v.into()
                    };
                    apply_theme(ui.ctx(), v);
                }
            }
        });
    });
    card(ui, |ui| {
        egui::Grid::new("limits")
            .num_columns(2)
            .spacing([24.0, 10.0])
            .show(ui, |ui| {
                ui.label("Tool rounds per request");
                ui.add(egui::DragValue::new(&mut c.max_steps).range(0..=500))
                    .on_hover_text("0: 40");
                ui.end_row();
                ui.label("Context, tokens");
                ui.add(egui::DragValue::new(&mut c.context_tokens).range(0..=2_000_000))
                    .on_hover_text("0: 64000");
                ui.end_row();
                ui.label("Session limit, tokens");
                ui.add(egui::DragValue::new(&mut c.budget_tokens))
                    .on_hover_text("0: none");
                ui.end_row();
                ui.label("Price in / out, $ per M");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.price_in).speed(0.01));
                    ui.add(egui::DragValue::new(&mut c.price_out).speed(0.01));
                });
                ui.end_row();
                ui.label("Session limit, $");
                ui.add(egui::DragValue::new(&mut c.budget_money).speed(0.1))
                    .on_hover_text("0: none");
                ui.end_row();
            });
    });
    card(ui, |ui| {
        ui.label(RichText::new("Extra instructions").font(medium(BODY)));
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::multiline(&mut c.instructions)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .hint_text("Always answer in Russian…"),
        );
    });
}
