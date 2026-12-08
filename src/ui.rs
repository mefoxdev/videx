//! Plugin panels: a plugin describes a panel as a tree of widgets (JSON) and
//! videx draws it with egui. What the person does in it goes back to the
//! plugin as an event; the plugin answers with the new tree. The plugin keeps
//! all the state; videx keeps only what is being typed until it is sent.
//! The protocol is in PLUGINS.md.

use crate::gui::{Pal, button, medium, pal};
use base64::Engine;
use eframe::egui::{self, CornerRadius, FontFamily, Frame, Margin, RichText, Stroke};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const RENDER: &str = "videx/ui.render";
pub const EVENT: &str = "videx/ui.event";

/// A panel a plugin offers (from `capabilities.experimental["videx/ui"]`).
#[derive(Clone, Debug, PartialEq)]
pub struct PanelInfo {
    pub server: String,
    pub id: String,
    pub title: String,
    pub icon: String,
}

pub fn panels_of(server: &str, capabilities: &Value) -> Vec<PanelInfo> {
    capabilities["experimental"]["videx/ui"]["panels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["id"].as_str()?.to_string();
            Some(PanelInfo {
                server: server.into(),
                title: p["title"].as_str().unwrap_or(&id).to_string(),
                icon: p["icon"].as_str().unwrap_or("").to_string(),
                id,
            })
        })
        .collect()
}

/// What a plugin answered to render or to an event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub ui: Option<Value>,
    /// A short message for the person.
    pub notice: Option<String>,
    /// What the person has open, for the agent's instructions.
    pub context: Option<String>,
    /// A request for the agent, put into the composer for the person to send.
    pub ask: Option<String>,
    /// A file of the project to open in a tab (relative to the project).
    pub open: Option<String>,
}

pub fn parse_answer(v: &Value) -> Answer {
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    Answer {
        ui: v.get("ui").filter(|u| u.is_object()).cloned(),
        notice: s("notice"),
        context: s("context"),
        ask: s("ask"),
        open: s("open"),
    }
}

/// Something the person did in a panel.
#[derive(Clone, Debug, PartialEq)]
pub struct UiEvent {
    pub widget: String,
    /// "click", "change" or "select".
    pub kind: &'static str,
    pub value: Value,
}

impl UiEvent {
    pub fn params(&self, panel: &str, state: &HashMap<String, Value>) -> Value {
        json!({
            "panel": panel,
            "widget": self.widget,
            "kind": self.kind,
            "value": self.value,
            "state": state,
        })
    }
}

/// An open panel: its tree and what is typed in it.
#[derive(Default)]
pub struct View {
    /// Shared, so drawing it every frame copies nothing.
    pub tree: std::sync::Arc<Value>,
    /// Values edited here, by widget id (sent with every event).
    pub state: HashMap<String, Value>,
    textures: HashMap<u64, egui::TextureHandle>,
}

impl View {
    pub fn set_tree(&mut self, tree: Value) {
        self.tree = std::sync::Arc::new(tree);
        self.state.clear();
    }

    /// Draws the tree; returns what the person did.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Vec<UiEvent> {
        let mut events = vec![];
        let tree = self.tree.clone();
        if tree.is_null() {
            return events;
        }
        let p = pal(ui.ctx());
        self.node(ui, &tree, &p, &mut events, 0);
        events
    }

    fn node<'a>(
        &mut self,
        ui: &mut egui::Ui,
        n: &'a Value,
        p: &Pal,
        ev: &mut Vec<UiEvent>,
        depth: usize,
    ) {
        if depth > 32 {
            return;
        }
        let id = n["id"].as_str().unwrap_or("").to_string();
        let text = n["text"].as_str().unwrap_or("");
        let children = |n: &'a Value| {
            n["children"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
        };
        match n["type"].as_str().unwrap_or("") {
            "column" => {
                ui.vertical(|ui| {
                    for c in children(n) {
                        self.node(ui, c, p, ev, depth + 1);
                    }
                });
            }
            "row" => {
                // a row with a field keeps it on the line (the field takes
                // what is left); a row of buttons wraps
                let kids = children(n);
                let fields = kids
                    .iter()
                    .any(|c| matches!(c["type"].as_str(), Some("input" | "select" | "slider")));
                let mut add = |ui: &mut egui::Ui| {
                    for c in kids {
                        self.node(ui, c, p, ev, depth + 1);
                    }
                };
                if fields {
                    ui.horizontal(|ui| add(ui));
                } else {
                    ui.horizontal_wrapped(|ui| add(ui));
                }
            }
            "group" => {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(t) = n["title"].as_str() {
                            ui.label(RichText::new(t).font(medium(14.0)));
                            ui.add_space(2.0);
                        }
                        for c in children(n) {
                            self.node(ui, c, p, ev, depth + 1);
                        }
                    });
                ui.add_space(4.0);
            }
            "scroll" => {
                let h = n["height"].as_f64().unwrap_or(240.0) as f32;
                egui::ScrollArea::vertical()
                    .id_salt(("scroll", &id, depth))
                    .max_height(h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for c in children(n) {
                            self.node(ui, c, p, ev, depth + 1);
                        }
                    });
            }
            "heading" => {
                ui.label(RichText::new(text).font(medium(17.0)));
            }
            "label" => {
                let mut t = RichText::new(text);
                t = match n["style"].as_str().unwrap_or("") {
                    "muted" => t.color(p.text3).size(12.5),
                    "small" => t.size(12.0),
                    "error" => t.color(p.error),
                    "success" => t.color(p.success),
                    "accent" => t.color(p.accent),
                    "mono" => t.family(FontFamily::Monospace).size(12.5),
                    "strong" => t.strong(),
                    _ => t,
                };
                ui.add(egui::Label::new(t).wrap());
            }
            "separator" => {
                ui.separator();
            }
            "space" => {
                ui.add_space(n["size"].as_f64().unwrap_or(8.0) as f32);
            }
            "button" => {
                let primary = n["style"].as_str() == Some("primary");
                let enabled = n["enabled"].as_bool().unwrap_or(true);
                let r = button(ui, text, primary, enabled);
                let r = match n["tooltip"].as_str() {
                    Some(t) => r.on_hover_text(t),
                    None => r,
                };
                if r.clicked() && enabled {
                    ev.push(UiEvent {
                        widget: id,
                        kind: "click",
                        value: Value::Null,
                    });
                }
            }
            "input" | "textarea" => {
                let multi = n["type"] == "textarea";
                let mut v = self.text_of(&id, n);
                let mut te = if multi {
                    egui::TextEdit::multiline(&mut v)
                        .desired_rows(n["rows"].as_u64().unwrap_or(4) as usize)
                } else {
                    egui::TextEdit::singleline(&mut v)
                };
                te = te
                    .desired_width(f32::INFINITY)
                    .hint_text(n["hint"].as_str().unwrap_or(""));
                if n["mono"] == json!(true) || (multi && n["mono"].is_null()) {
                    te = te.font(egui::TextStyle::Monospace);
                }
                let r = ui.add(te);
                if r.changed() {
                    self.state.insert(id.clone(), Value::String(v.clone()));
                }
                let entered =
                    !multi && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let left = r.lost_focus() && self.state.contains_key(&id);
                if entered || left {
                    ev.push(UiEvent {
                        widget: id,
                        kind: "change",
                        value: Value::String(v),
                    });
                }
            }
            "checkbox" => {
                let mut v = self
                    .state
                    .get(&id)
                    .and_then(Value::as_bool)
                    .unwrap_or(n["value"].as_bool().unwrap_or(false));
                if ui.checkbox(&mut v, text).changed() {
                    self.state.insert(id.clone(), Value::Bool(v));
                    ev.push(UiEvent {
                        widget: id,
                        kind: "change",
                        value: Value::Bool(v),
                    });
                }
            }
            "slider" => {
                let mut v = self
                    .state
                    .get(&id)
                    .and_then(Value::as_f64)
                    .unwrap_or(n["value"].as_f64().unwrap_or(0.0));
                let (lo, hi) = (
                    n["min"].as_f64().unwrap_or(0.0),
                    n["max"].as_f64().unwrap_or(1.0),
                );
                let mut s = egui::Slider::new(&mut v, lo..=hi.max(lo)).text(text);
                if let Some(step) = n["step"].as_f64() {
                    s = s.step_by(step);
                }
                let r = ui.add(s);
                if r.changed() {
                    self.state.insert(id.clone(), json!(v));
                }
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    ev.push(UiEvent {
                        widget: id,
                        kind: "change",
                        value: json!(v),
                    });
                }
            }
            "select" => {
                let opts: Vec<(String, String)> = n["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| match o {
                        Value::String(s) => (s.clone(), s.clone()),
                        o => (
                            o["value"].as_str().unwrap_or("").to_string(),
                            o["text"]
                                .as_str()
                                .or(o["value"].as_str())
                                .unwrap_or("")
                                .to_string(),
                        ),
                    })
                    .collect();
                let cur = self
                    .state
                    .get(&id)
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| n["value"].as_str().unwrap_or("").to_string());
                let shown = opts
                    .iter()
                    .find(|(v, _)| *v == cur)
                    .map(|(_, t)| t.clone())
                    .unwrap_or(cur.clone());
                let mut picked = None;
                ui.horizontal(|ui| {
                    if !text.is_empty() {
                        ui.label(text);
                    }
                    egui::ComboBox::from_id_salt(("select", &id))
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for (v, t) in &opts {
                                if ui.selectable_label(*v == cur, t).clicked() {
                                    picked = Some(v.clone());
                                }
                            }
                        });
                });
                if let Some(v) = picked {
                    self.state.insert(id.clone(), Value::String(v.clone()));
                    ev.push(UiEvent {
                        widget: id,
                        kind: "change",
                        value: Value::String(v),
                    });
                }
            }
            "list" => {
                let sel = n["selected"].as_str().unwrap_or("");
                for item in n["items"].as_array().into_iter().flatten() {
                    self.item(ui, &id, item, sel, p, ev);
                }
            }
            "tree" => {
                let sel = n["selected"].as_str().unwrap_or("").to_string();
                for item in n["items"].as_array().into_iter().flatten() {
                    self.tree_item(ui, &id, item, &sel, p, ev, 0);
                }
            }
            "image" => {
                let data = n["png"].as_str().unwrap_or("");
                if let Some(t) =
                    self.texture(ui.ctx(), data, n["pixelated"].as_bool().unwrap_or(true))
                {
                    let [w, h] = t.resolution();
                    let max = n["width"]
                        .as_f64()
                        .map(|w| w as f32)
                        .unwrap_or(ui.available_width())
                        .min(ui.available_width());
                    let scale = (max / w.max(1) as f32).min(if n["width"].is_null() {
                        4.0
                    } else {
                        f32::MAX
                    });
                    let size = egui::vec2(w as f32 * scale, h as f32 * scale);
                    let r = ui.add(egui::Image::new((t.id(), size)).sense(if id.is_empty() {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click()
                    }));
                    if r.clicked()
                        && let Some(pos) = r.interact_pointer_pos()
                    {
                        // where it was clicked, in the picture's own pixels
                        let rel = (pos - r.rect.min) / scale;
                        ev.push(UiEvent {
                            widget: id,
                            kind: "click",
                            value: json!({"x": rel.x.floor(), "y": rel.y.floor()}),
                        });
                    }
                }
            }
            "code" => {
                Frame::new()
                    .fill(p.code)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(text).family(FontFamily::Monospace).size(12.0),
                            )
                            .wrap(),
                        );
                    });
            }
            "progress" => {
                let v = n["value"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                let mut b = egui::ProgressBar::new(v);
                if !text.is_empty() {
                    b = b.text(text);
                }
                ui.add(b);
            }
            "" => {}
            other => {
                ui.label(
                    RichText::new(format!("(unknown widget {other:?})"))
                        .size(12.0)
                        .color(p.text3),
                );
            }
        }
    }

    fn text_of(&self, id: &str, n: &Value) -> String {
        self.state
            .get(id)
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| n["value"].as_str().unwrap_or("").to_string())
    }

    fn item(
        &mut self,
        ui: &mut egui::Ui,
        list: &str,
        item: &Value,
        sel: &str,
        p: &Pal,
        ev: &mut Vec<UiEvent>,
    ) {
        let iid = item["id"].as_str().unwrap_or("").to_string();
        let text = item["text"].as_str().unwrap_or(&iid).to_string();
        let r = ui
            .horizontal(|ui| {
                let r = ui.selectable_label(iid == sel && !sel.is_empty(), text);
                if let Some(d) = item["detail"].as_str() {
                    ui.label(RichText::new(d).size(12.0).color(p.text3));
                }
                r
            })
            .inner;
        if r.clicked() {
            ev.push(UiEvent {
                widget: list.into(),
                kind: "select",
                value: Value::String(iid),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tree_item(
        &mut self,
        ui: &mut egui::Ui,
        tree: &str,
        item: &Value,
        sel: &str,
        p: &Pal,
        ev: &mut Vec<UiEvent>,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        let kids = item["children"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[]);
        if kids.is_empty() {
            self.item(ui, tree, item, sel, p, ev);
            return;
        }
        let iid = item["id"].as_str().unwrap_or("").to_string();
        let text = item["text"].as_str().unwrap_or(&iid).to_string();
        let open = item["open"].as_bool().unwrap_or(depth < 2);
        let id = ui.make_persistent_id(("tree", tree, &iid));
        // the arrow folds, the name selects
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open)
            .show_header(ui, |ui| {
                let r = ui.selectable_label(iid == sel && !sel.is_empty(), &text);
                if let Some(d) = item["detail"].as_str() {
                    ui.label(RichText::new(d).size(12.0).color(p.text3));
                }
                if r.clicked() {
                    ev.push(UiEvent {
                        widget: tree.into(),
                        kind: "select",
                        value: Value::String(iid.clone()),
                    });
                }
            })
            .body(|ui| {
                for k in kids {
                    self.tree_item(ui, tree, k, sel, p, ev, depth + 1);
                }
            });
    }

    fn texture(
        &mut self,
        ctx: &egui::Context,
        b64: &str,
        pixelated: bool,
    ) -> Option<egui::TextureHandle> {
        use std::hash::{Hash, Hasher};
        if b64.is_empty() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        b64.hash(&mut h);
        let key = h.finish();
        if let Some(t) = self.textures.get(&key) {
            return Some(t.clone());
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
        let opts = if pixelated {
            egui::TextureOptions::NEAREST
        } else {
            egui::TextureOptions::LINEAR
        };
        let t = ctx.load_texture(format!("panel-{key}"), color, opts);
        if self.textures.len() > 64 {
            self.textures.clear();
        }
        self.textures.insert(key, t.clone());
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_come_from_capabilities() {
        let caps = json!({"tools":{},"experimental":{"videx/ui":{"panels":[
            {"id":"project","title":"Project","icon":"folder"},{"id":"bare"},{"title":"no id"}]}}});
        let p = panels_of("vide-dev", &caps);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].title, "Project");
        assert_eq!(p[1].title, "bare");
        assert!(panels_of("x", &json!({})).is_empty());
    }

    #[test]
    fn answers_are_read_loosely() {
        let a = parse_answer(&json!({"ui":{"type":"label","text":"hi"},"notice":"done","ask":""}));
        assert!(a.ui.is_some());
        assert_eq!(a.notice.as_deref(), Some("done"));
        assert_eq!(a.ask, None);
        assert_eq!(parse_answer(&json!({"ui": "not a tree"})).ui, None);
    }

    #[test]
    fn events_carry_the_state() {
        let mut st = HashMap::new();
        st.insert("name".to_string(), json!("Mint"));
        let e = UiEvent {
            widget: "save".into(),
            kind: "click",
            value: Value::Null,
        };
        let v = e.params("main", &st);
        assert_eq!(v["state"]["name"], "Mint");
        assert_eq!(v["kind"], "click");
    }
}
