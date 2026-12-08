//! The project's files, in videx itself: a tree of the folder, and tabs that
//! open files beside the chat. Text opens in an editor (saved with Ctrl+S),
//! pictures in a viewer (Vimg's .vimg with its frames and animations), sounds
//! in a player (Vtune's .vtune synthesized). A file the agent changes is read
//! again, unless it has unsaved edits.

use crate::gui::{Icon, Pal, button, draw_icon, medium};
use crate::media::{self, Kind, Picture, Player, Sound};
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, vec2,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

const MAX_TEXT: u64 = 4 << 20;
const MAX_ENTRIES: usize = 5000;
const SKIP: &[&str] = &[".git", "target", "node_modules", ".venv", "__pycache__"];

pub struct Entry {
    pub rel: PathBuf,
    pub name: String,
    pub dir: bool,
    pub children: Vec<Entry>,
}

pub enum Content {
    Loading(Receiver<Content>),
    Text {
        text: String,
        saved: String,
    },
    Picture {
        pic: Picture,
        textures: Vec<Option<TextureHandle>>,
        frame: usize,
        anim: Option<usize>,
        playing: bool,
        since: Instant,
        zoom: f32,
    },
    Sound {
        snd: Sound,
        player: Option<Player>,
        looping: bool,
        error: Option<String>,
    },
    Binary(u64),
    Error(String),
}

pub struct Tab {
    pub rel: PathBuf,
    pub abs: PathBuf,
    pub content: Content,
    mtime: Option<SystemTime>,
    notice: Option<(bool, String)>,
}

impl Tab {
    pub fn title(&self) -> String {
        let name = self
            .rel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.dirty() {
            format!("● {name}")
        } else {
            name
        }
    }

    pub fn dirty(&self) -> bool {
        matches!(&self.content, Content::Text { text, saved } if text != saved)
    }
}

pub struct Files {
    pub root: PathBuf,
    pub tree: Vec<Entry>,
    truncated: bool,
    scanned: Option<Instant>,
    open_dirs: BTreeSet<PathBuf>,
    pub tabs: Vec<Tab>,
    /// The tab shown instead of the chat; None: the chat.
    pub active: Option<usize>,
    checked: Instant,
    filter: String,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Files {
    pub fn new(root: PathBuf) -> Files {
        Files {
            root,
            tree: vec![],
            truncated: false,
            scanned: None,
            open_dirs: BTreeSet::new(),
            tabs: vec![],
            active: None,
            checked: Instant::now(),
            filter: String::new(),
        }
    }

    /// Another project: the tree is read again and the tabs close.
    pub fn set_root(&mut self, root: PathBuf) {
        if root != self.root {
            *self = Files::new(root);
        }
    }

    fn scan(&mut self) {
        let mut count = 0;
        self.truncated = false;
        let mut trunc = false;
        self.tree = walk(&self.root, Path::new(""), 0, &mut count, &mut trunc);
        self.truncated = trunc;
        self.scanned = Some(Instant::now());
    }

    /// Opens a file (relative to the project, or absolute inside it) in a tab.
    pub fn open(&mut self, path: &Path) {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let rel = abs.strip_prefix(&self.root).unwrap_or(&abs).to_path_buf();
        if let Some(i) = self.tabs.iter().position(|t| t.abs == abs) {
            self.active = Some(i);
            return;
        }
        let tab = Tab {
            content: load(&abs, false),
            mtime: mtime(&abs),
            rel,
            abs,
            notice: None,
        };
        self.tabs.push(tab);
        self.active = Some(self.tabs.len() - 1);
    }

    fn close(&mut self, i: usize) {
        self.tabs.remove(i);
        self.active = match self.active {
            Some(a) if a == i => {
                if self.tabs.is_empty() {
                    None
                } else {
                    Some(i.min(self.tabs.len() - 1))
                }
            }
            Some(a) if a > i => Some(a - 1),
            a => a,
        };
    }

    /// Once a second: files changed on disk (by the agent) are read again,
    /// unless they have unsaved edits; loading tabs pick up their content.
    pub fn poll(&mut self) {
        for t in &mut self.tabs {
            if let Content::Loading(rx) = &t.content
                && let Ok(c) = rx.try_recv()
            {
                t.content = c;
            }
        }
        if self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        for t in &mut self.tabs {
            let m = mtime(&t.abs);
            if m != t.mtime && !t.dirty() && !matches!(t.content, Content::Loading(_)) {
                t.mtime = m;
                let as_text = matches!(t.content, Content::Text { .. });
                t.content = load(&t.abs, as_text);
                t.notice = Some((false, "Read again: it changed on disk".into()));
            }
        }
        if self
            .scanned
            .is_none_or(|s| s.elapsed() > Duration::from_secs(3))
        {
            self.scan();
        }
    }

    pub fn loading(&self) -> bool {
        self.tabs
            .iter()
            .any(|t| matches!(t.content, Content::Loading(_)))
            || self.tabs.iter().any(|t| {
                matches!(
                    &t.content,
                    Content::Sound {
                        player: Some(_),
                        ..
                    }
                ) || matches!(&t.content, Content::Picture { playing: true, .. })
            })
    }

    /// The file tree; a click opens the file.
    pub fn tree_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        if self.scanned.is_none() {
            self.scan();
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("Find a file")
                    .desired_width(ui.available_width() - 52.0),
            );
            if ui
                .small_button("⟳")
                .on_hover_text("Read the folder again")
                .clicked()
            {
                self.scan();
            }
        });
        ui.add_space(4.0);
        let filter = self.filter.to_lowercase();
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("files-tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filter.is_empty() {
                    for e in &self.tree {
                        entry_ui(ui, e, &mut self.open_dirs, &mut open, p, 0);
                    }
                } else {
                    let mut hits = vec![];
                    flat(&self.tree, &filter, &mut hits);
                    for rel in hits.into_iter().take(300) {
                        let name = rel.to_string_lossy().into_owned();
                        if ui
                            .add(egui::Button::new(RichText::new(name).size(13.0)).frame(false))
                            .clicked()
                        {
                            open = Some(rel);
                        }
                    }
                }
                if self.truncated {
                    ui.label(
                        RichText::new(format!("Only the first {MAX_ENTRIES} entries are shown"))
                            .size(12.0)
                            .color(p.text3),
                    );
                }
            });
        if let Some(rel) = open {
            self.open(&rel);
        }
    }

    /// The tabs row above the chat: Chat, then the open files.
    pub fn tabs_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let mut close = None;
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            if ui
                .selectable_label(self.active.is_none(), RichText::new("Chat").size(13.0))
                .clicked()
            {
                self.active = None;
            }
            for (i, t) in self.tabs.iter().enumerate() {
                let on = self.active == Some(i);
                let r = ui
                    .selectable_label(on, RichText::new(t.title()).size(13.0))
                    .on_hover_text(t.rel.to_string_lossy());
                if r.clicked() {
                    self.active = Some(i);
                }
                if r.middle_clicked() {
                    close = Some(i);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("×").size(13.0).color(p.text3))
                            .frame(false),
                    )
                    .on_hover_text("Close")
                    .clicked()
                {
                    close = Some(i);
                }
                ui.add_space(4.0);
            }
        });
        if let Some(i) = close {
            self.close(i);
        }
    }

    /// The active file.
    pub fn view_ui(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let Some(i) = self.active else { return };
        let Some(t) = self.tabs.get_mut(i) else {
            self.active = None;
            return;
        };
        // the header: path, what it is, actions
        let mut reopen_as_text = None;
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new(t.rel.to_string_lossy()).font(medium(14.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                match &t.content {
                    Content::Text { .. } => {
                        let dirty = t.dirty();
                        let save = ui.input_mut(|inp| {
                            inp.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
                        });
                        if (button(ui, "Save", true, dirty).clicked() || save) && dirty {
                            t.notice = Some(save_tab(t));
                        }
                        if dirty
                            && button(ui, "Revert", false, true).clicked()
                            && let Content::Text { text, saved } = &mut t.content
                        {
                            *text = saved.clone();
                        }
                        if media::kind_of(&t.abs) != Kind::Text
                            && button(ui, "Show", false, !dirty).clicked()
                        {
                            reopen_as_text = Some(false);
                        }
                    }
                    Content::Picture { .. } | Content::Sound { .. } => {
                        if button(ui, "Edit as text", false, true)
                            .on_hover_text("Open the file's text (JSON for .vimg and .vtune)")
                            .clicked()
                        {
                            reopen_as_text = Some(true);
                        }
                    }
                    Content::Binary(_) | Content::Error(_) => {
                        if button(ui, "Open as text", false, true).clicked() {
                            reopen_as_text = Some(true);
                        }
                    }
                    Content::Loading(_) => {
                        ui.add(egui::Spinner::new().size(14.0));
                    }
                }
            });
        });
        if let Some(as_text) = reopen_as_text {
            if let Content::Sound {
                player: Some(pl), ..
            } = &t.content
            {
                pl.stop();
            }
            t.content = load(&t.abs, as_text);
        }
        if let Some((err, n)) = &t.notice {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(
                    RichText::new(n)
                        .size(12.0)
                        .color(if *err { p.error } else { p.text3 }),
                );
            });
        }
        ui.separator();
        let ctx = ui.ctx().clone();
        match &mut t.content {
            Content::Loading(_) => {
                ui.centered_and_justified(|ui| ui.label(RichText::new("Opening…").color(p.text3)));
            }
            Content::Error(e) => {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(e.as_str()).color(p.error)));
            }
            Content::Binary(n) => {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(format!("A binary file of {}", size(*n))).color(p.text3))
                });
            }
            Content::Text { text, .. } => text_ui(ui, text, &t.rel, p),
            Content::Picture {
                pic,
                textures,
                frame,
                anim,
                playing,
                since,
                zoom,
            } => picture_ui(
                ui, &ctx, pic, textures, frame, anim, playing, since, zoom, p,
            ),
            Content::Sound {
                snd,
                player,
                looping,
                error,
            } => sound_ui(ui, snd, player, looping, error, p),
        }
    }
}

fn save_tab(t: &mut Tab) -> (bool, String) {
    let Content::Text { text, saved } = &mut t.content else {
        return (true, "nothing to save".into());
    };
    match std::fs::write(&t.abs, text.as_bytes()) {
        Ok(()) => {
            *saved = text.clone();
            t.mtime = mtime(&t.abs);
            (false, "Saved".into())
        }
        Err(e) => (true, format!("Not saved: {e}")),
    }
}

/// Reads a file into what its tab shows; pictures and sounds in a thread.
fn load(abs: &Path, as_text: bool) -> Content {
    let meta = match std::fs::metadata(abs) {
        Ok(m) => m,
        Err(e) => return Content::Error(e.to_string()),
    };
    let kind = if as_text {
        Kind::Text
    } else {
        media::kind_of(abs)
    };
    match kind {
        Kind::Image | Kind::Audio => {
            let (tx, rx) = channel();
            let p = abs.to_path_buf();
            std::thread::spawn(move || {
                let c = if kind == Kind::Image {
                    match media::load_picture(&p) {
                        Ok(pic) => Content::Picture {
                            textures: vec![None; pic.frames.len()],
                            anim: if pic.anims.is_empty() { None } else { Some(0) },
                            playing: !pic.anims.is_empty(),
                            pic,
                            frame: 0,
                            since: Instant::now(),
                            zoom: 0.0,
                        },
                        Err(e) => Content::Error(e),
                    }
                } else {
                    match media::load_sound(&p) {
                        Ok(snd) => Content::Sound {
                            snd,
                            player: None,
                            looping: false,
                            error: None,
                        },
                        Err(e) => Content::Error(e),
                    }
                };
                let _ = tx.send(c);
            });
            Content::Loading(rx)
        }
        _ => {
            if meta.len() > MAX_TEXT {
                return Content::Binary(meta.len());
            }
            match std::fs::read(abs) {
                Ok(b) => match String::from_utf8(b) {
                    Ok(s) if !s.contains('\0') => Content::Text {
                        saved: s.clone(),
                        text: s,
                    },
                    _ => Content::Binary(meta.len()),
                },
                Err(e) => Content::Error(e.to_string()),
            }
        }
    }
}

fn size(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{n} bytes"),
    }
}

fn walk(root: &Path, rel: &Path, depth: usize, count: &mut usize, trunc: &mut bool) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else {
        return vec![];
    };
    let mut items: Vec<(String, bool)> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let ty = e.file_type().ok()?;
            if ty.is_symlink() || SKIP.contains(&n.as_str()) {
                return None;
            }
            Some((n, ty.is_dir()))
        })
        .collect();
    // folders first, then by name; hidden files last
    items.sort_by(|a, b| {
        (!a.1, a.0.starts_with('.'), a.0.to_lowercase()).cmp(&(
            !b.1,
            b.0.starts_with('.'),
            b.0.to_lowercase(),
        ))
    });
    let mut out = vec![];
    for (name, dir) in items {
        if *count >= MAX_ENTRIES {
            *trunc = true;
            break;
        }
        *count += 1;
        let r = rel.join(&name);
        let children = if dir && depth < 12 {
            walk(root, &r, depth + 1, count, trunc)
        } else {
            vec![]
        };
        out.push(Entry {
            rel: r,
            name,
            dir,
            children,
        });
    }
    out
}

fn flat(es: &[Entry], filter: &str, out: &mut Vec<PathBuf>) {
    for e in es {
        if e.dir {
            flat(&e.children, filter, out);
        } else if e.rel.to_string_lossy().to_lowercase().contains(filter) {
            out.push(e.rel.clone());
        }
    }
}

fn entry_ui(
    ui: &mut egui::Ui,
    e: &Entry,
    open_dirs: &mut BTreeSet<PathBuf>,
    open: &mut Option<PathBuf>,
    p: &Pal,
    depth: usize,
) {
    let is_open = open_dirs.contains(&e.rel);
    let r = ui
        .horizontal(|ui| {
            ui.add_space(depth as f32 * 14.0);
            let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            let (icon, color) = if e.dir {
                (
                    if is_open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    p.text3,
                )
            } else {
                match media::kind_of(&e.rel) {
                    Kind::Image | Kind::Audio => (Icon::Doc, p.accent),
                    _ => (Icon::Doc, p.text3),
                }
            };
            draw_icon(ui.painter(), rect, icon, color);
            ui.add(
                egui::Label::new(RichText::new(&e.name).size(13.5).color(if e.dir {
                    p.text
                } else {
                    p.text2
                }))
                .truncate()
                .sense(Sense::click()),
            )
        })
        .inner;
    if r.clicked() {
        if e.dir {
            if is_open {
                open_dirs.remove(&e.rel);
            } else {
                open_dirs.insert(e.rel.clone());
            }
        } else {
            *open = Some(e.rel.clone());
        }
    }
    if e.dir && is_open {
        for c in &e.children {
            entry_ui(ui, c, open_dirs, open, p, depth + 1);
        }
    }
}

fn text_ui(ui: &mut egui::Ui, text: &mut String, rel: &Path, p: &Pal) {
    let lines = text.lines().count().max(1);
    let ext = rel
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    egui::ScrollArea::both()
        .id_salt(("editor", rel))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add_space(10.0);
                // line numbers
                let nums: String = (1..=lines).map(|n| format!("{n}\n")).collect();
                ui.add(
                    egui::Label::new(
                        RichText::new(nums.trim_end())
                            .font(FontId::monospace(13.0))
                            .color(p.text3),
                    )
                    .selectable(false),
                );
                let _ = ext;
                ui.add(
                    egui::TextEdit::multiline(text)
                        .font(FontId::monospace(13.0))
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(lines.max(30))
                        .frame(Frame::NONE)
                        .lock_focus(true),
                );
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn picture_ui(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    pic: &Picture,
    textures: &mut [Option<TextureHandle>],
    frame: &mut usize,
    anim: &mut Option<usize>,
    playing: &mut bool,
    since: &mut Instant,
    zoom: &mut f32,
    p: &Pal,
) {
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.label(RichText::new(&pic.info).size(12.5).color(p.text3));
    });
    // frames and animations
    if pic.frames.len() > 1 || !pic.anims.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if !pic.anims.is_empty() {
                let name = anim
                    .and_then(|a| pic.anims.get(a))
                    .map(|a| a.0.clone())
                    .unwrap_or_else(|| "frames".into());
                egui::ComboBox::from_id_salt("pic-anim")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(anim.is_none(), "frames").clicked() {
                            *anim = None;
                            *playing = false;
                        }
                        for (i, a) in pic.anims.iter().enumerate() {
                            if ui.selectable_label(*anim == Some(i), &a.0).clicked() {
                                *anim = Some(i);
                                *playing = true;
                                *since = Instant::now();
                            }
                        }
                    });
                if anim.is_some()
                    && button(ui, if *playing { "Pause" } else { "Play" }, false, true).clicked()
                {
                    *playing = !*playing;
                    *since = Instant::now();
                }
            }
            if anim.is_none() || !*playing {
                let mut f = *frame;
                ui.add(egui::Slider::new(&mut f, 0..=pic.frames.len() - 1).text("frame"));
                *frame = f;
            }
        });
    }
    if *playing && let Some(a) = anim.and_then(|a| pic.anims.get(a)) {
        let total: u32 = a.2.iter().sum::<u32>().max(1);
        let mut t = (since.elapsed().as_millis() as u64 % total as u64) as u32;
        for (k, ms) in a.2.iter().enumerate() {
            if t < *ms {
                *frame = a.1[k];
                break;
            }
            t -= ms;
        }
        ctx.request_repaint_after(Duration::from_millis(15));
    }
    let f = (*frame).min(pic.frames.len() - 1);
    let tex = textures[f].get_or_insert_with(|| {
        let img = egui::ColorImage::from_rgba_unmultiplied([pic.w, pic.h], &pic.frames[f]);
        ctx.load_texture(format!("pic-{f}-{:p}", pic), img, TextureOptions::NEAREST)
    });
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        for (label, z) in [
            ("Fit", 0.0),
            ("1×", 1.0),
            ("2×", 2.0),
            ("4×", 4.0),
            ("8×", 8.0),
        ] {
            if ui.selectable_label(*zoom == z, label).clicked() {
                *zoom = z;
            }
        }
    });
    egui::ScrollArea::both()
        .id_salt("pic")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_size() - vec2(32.0, 32.0);
            let scale = if *zoom == 0.0 {
                // fit, in whole steps for pixel art when it is small
                let s = (avail.x / pic.w as f32)
                    .min(avail.y / pic.h as f32)
                    .max(0.01);
                if s >= 1.0 { s.floor() } else { s }
            } else {
                *zoom
            };
            let size = vec2(pic.w as f32 * scale, pic.h as f32 * scale);
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                checker(ui.painter(), rect, p);
                ui.painter().image(
                    tex.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(1.0, p.border),
                    egui::StrokeKind::Outside,
                );
            });
        });
}

/// The checkerboard behind transparent pixels.
fn checker(painter: &egui::Painter, rect: egui::Rect, p: &Pal) {
    let cell = 8.0;
    let (a, b) = (p.card, p.code);
    painter.rect_filled(rect, 0.0, a);
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { 0.0 } else { cell };
        while x < rect.right() {
            let r = egui::Rect::from_min_max(
                egui::pos2(x, y),
                egui::pos2((x + cell).min(rect.right()), (y + cell).min(rect.bottom())),
            );
            painter.rect_filled(r, 0.0, b);
            x += cell * 2.0;
        }
        y += cell;
        row += 1;
    }
}

fn clock(s: f64) -> String {
    format!("{}:{:04.1}", (s / 60.0) as u64, s % 60.0)
}

fn sound_ui(
    ui: &mut egui::Ui,
    snd: &Sound,
    player: &mut Option<Player>,
    looping: &mut bool,
    error: &mut Option<String>,
    p: &Pal,
) {
    if let Some(pl) = player.as_ref() {
        if let Some(e) = pl.error.lock().unwrap().take() {
            *error = Some(e);
        }
        if pl.finished() {
            *player = None;
        }
    }
    let len = snd.seconds();
    let pos = player.as_ref().map(|pl| pl.position()).unwrap_or(0.0);
    Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.label(RichText::new(&snd.info).size(12.5).color(p.text3));
            ui.add_space(8.0);
            // the waveform, with where it plays; a click plays from there
            let w = ui.available_width();
            let (rect, r) = ui.allocate_exact_size(vec2(w, 96.0), Sense::click());
            ui.painter().rect_filled(rect, 8.0, p.card);
            let n = snd.peaks.len().max(1);
            let mid = rect.center().y;
            for (i, &v) in snd.peaks.iter().enumerate() {
                let x = rect.left() + (i as f32 + 0.5) * rect.width() / n as f32;
                let h = (v.min(1.0) * rect.height() * 0.45).max(0.5);
                let played = len > 0.0 && (i as f64 / n as f64) < pos / len;
                ui.painter().line_segment(
                    [egui::pos2(x, mid - h), egui::pos2(x, mid + h)],
                    Stroke::new(
                        (rect.width() / n as f32).max(1.0),
                        if played { p.accent } else { p.text3 },
                    ),
                );
            }
            if player.is_some() && len > 0.0 {
                let x = rect.left() + (pos / len) as f32 * rect.width();
                ui.painter().line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    Stroke::new(2.0, p.text),
                );
                ui.ctx().request_repaint_after(Duration::from_millis(30));
            }
            let mut start_at = None;
            if r.clicked()
                && let Some(c) = r.interact_pointer_pos()
            {
                start_at = Some(((c.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * len);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let playing = player.is_some();
                if button(ui, if playing { "Stop" } else { "Play" }, true, true).clicked() {
                    if playing {
                        if let Some(pl) = player.take() {
                            pl.stop();
                        }
                    } else {
                        start_at = Some(0.0);
                    }
                }
                if ui.checkbox(looping, "Loop").changed() && playing {
                    start_at = Some(pos);
                }
                ui.label(
                    RichText::new(format!("{} / {}", clock(pos), clock(len)))
                        .font(FontId::monospace(13.0))
                        .color(p.text2),
                );
            });
            if let Some(at) = start_at {
                if let Some(pl) = player.take() {
                    pl.stop();
                }
                match Player::start(snd, at, *looping) {
                    Ok(pl) => {
                        *player = Some(pl);
                        *error = None;
                    }
                    Err(e) => *error = Some(e),
                }
            }
            if let Some(e) = error {
                ui.label(RichText::new(e.as_str()).size(12.5).color(p.error));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_edits_saves_and_follows_the_disk() {
        let d = std::env::temp_dir().join(format!("videx-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("scripts/hero.tdsl"), "when start\n").unwrap();
        std::fs::write(d.join("blob.bin"), [0u8, 1, 2]).unwrap();
        let mut f = Files::new(d.clone());
        f.scan();
        let names: Vec<_> = f.tree.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["scripts", "blob.bin"],
            ".git is not shown, folders first"
        );
        f.open(Path::new("scripts/hero.tdsl"));
        assert_eq!(f.active, Some(0));
        if let Content::Text { text, .. } = &mut f.tabs[0].content {
            text.push_str("\tshow\n");
        }
        assert!(f.tabs[0].dirty());
        let (err, _) = save_tab(&mut f.tabs[0]);
        assert!(!err);
        assert_eq!(
            std::fs::read_to_string(d.join("scripts/hero.tdsl")).unwrap(),
            "when start\n\tshow\n"
        );
        f.open(Path::new("blob.bin"));
        assert!(matches!(f.tabs[1].content, Content::Binary(3)));
        f.open(Path::new("scripts/hero.tdsl"));
        assert_eq!(
            (f.tabs.len(), f.active),
            (2, Some(0)),
            "an open file is not opened twice"
        );
        f.close(0);
        assert_eq!(f.active, Some(0));
        let _ = std::fs::remove_dir_all(&d);
    }
}
