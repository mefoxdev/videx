//! The Login button at the bottom of the sidebar, and the panel that slides
//! out of it: the sign-in providers (Telegram; Discord later) and, for
//! Telegram, a card with a QR code to sign in on a phone and a button to
//! sign in in this computer's browser.
//!
//! Both ways end in the same ViDE account (account.rs); signed in, the button
//! shows the account's name and opens Settings → Account.

use crate::account::{self, QrLogin};
use crate::gui::{BODY, Icon, SECONDARY, alpha, draw_icon, medium, pal};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
    emath::easing, pos2, vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// The neon of the Telegram label and the card's accents.
const NEON: Color32 = Color32::from_rgb(34, 211, 238);
const NEON_CORE: Color32 = Color32::from_rgb(224, 253, 255);

const SLIDE: f32 = 0.42; // seconds, ease-out
const PROVIDER: Vec2 = vec2(196.0, 46.0);
const CARD_W: f32 = 232.0;
const QR_SIDE: f32 = 196.0;
const PAD: f32 = 12.0;

pub enum Action {
    None,
    /// Signed in: the button opens Settings → Account.
    OpenAccount,
}

enum Msg {
    Qr(String),
    Url(String),
    Done(Result<account::Saved, String>),
}

/// A sign-in running in the background (the QR code's polling, or the
/// browser on this computer).
struct Job {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    browser: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct LoginUi {
    saved: Option<account::Saved>,
    loaded: bool,
    open: bool,
    telegram: bool,
    qr_job: Option<Job>,
    browser_job: Option<Job>,
    qr_url: Option<String>,
    qr_tex: Option<(String, egui::TextureHandle)>,
    browser_url: Option<String>,
    message: Option<(bool, String)>,
    /// Signed in from the panel: it closes a moment later.
    close_at: Option<Instant>,
    button: Option<Rect>,
}

impl LoginUi {
    /// Reads account.json again (after Settings may have signed in or out).
    pub fn reload(&mut self) {
        self.saved = account::load();
        self.loaded = true;
    }

    /// The button, in the sidebar's bottom row.
    pub fn button_ui(&mut self, ui: &mut egui::Ui) -> Action {
        if !self.loaded {
            self.reload();
        }
        let p = pal(ui.ctx());
        let (label, signed) = match &self.saved {
            Some(s) => (short_name(&s.account), true),
            None => ("Login".to_string(), false),
        };
        let font = medium(BODY);
        let text_w = ui
            .painter()
            .layout_no_wrap(label.clone(), font.clone(), p.text)
            .size()
            .x;
        let w = (text_w + if signed { 46.0 } else { 32.0 }).clamp(84.0, 150.0);
        let (rect, r) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
        self.button = Some(rect);
        let hover = r.hovered();
        let (fill, fg) = if signed {
            (if hover { p.hover } else { Color32::TRANSPARENT }, p.text)
        } else if self.open {
            (p.nav_active, p.text)
        } else {
            (
                if hover {
                    alpha(p.primary_fill, 0.88)
                } else {
                    p.primary_fill
                },
                p.primary_text,
            )
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(18), fill);
        if signed || self.open {
            painter.rect_stroke(
                rect,
                CornerRadius::same(18),
                Stroke::new(1.0, p.border_strong),
                StrokeKind::Inside,
            );
        }
        let mut x = rect.center().x;
        if signed {
            let ir = Rect::from_center_size(
                pos2(rect.left() + 18.0, rect.center().y),
                Vec2::splat(16.0),
            );
            draw_icon(painter, ir, Icon::User, p.text2);
            x = rect.left() + 30.0 + (rect.width() - 38.0) / 2.0;
        }
        let shown = crate::gui::truncate_to(ui, &label, w - if signed { 44.0 } else { 20.0 });
        ui.painter().text(
            pos2(x, rect.center().y),
            Align2::CENTER_CENTER,
            shown,
            font,
            fg,
        );
        let r = r.on_hover_text(if signed {
            "Your ViDE account"
        } else {
            "Sign in to your ViDE account"
        });
        if r.clicked() {
            if signed {
                return Action::OpenAccount;
            }
            self.toggle();
        }
        Action::None
    }

    fn toggle(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.qr_job = None;
        self.qr_url = None;
        self.telegram = false;
    }

    /// The panel; call once a frame after the sidebar.
    pub fn panel_ui(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        if let Some(t) = self.close_at
            && Instant::now() >= t
        {
            self.close_at = None;
            self.open = false;
            self.stop();
        }
        let t = ctx.animate_bool_with_time_and_easing(
            Id::unique("videx-login-panel"),
            self.open,
            SLIDE,
            easing::cubic_out,
        );
        if t <= 0.0 {
            return;
        }
        let tg = ctx.animate_bool_with_time_and_easing(
            Id::unique("videx-login-telegram"),
            self.telegram,
            SLIDE,
            easing::cubic_out,
        );
        let p = pal(ctx);
        let Some(button) = self.button else { return };

        // the panel: providers on the left, the Telegram card on the right,
        // the bottom level with the button's
        let card_h = PAD + QR_SIDE + 12.0 + 22.0 + 8.0 + 36.0 + 8.0 + 34.0 + PAD;
        let providers_h = PROVIDER.y * 2.0 + 8.0;
        let w_closed = PROVIDER.x + PAD * 2.0;
        let w_open = w_closed + CARD_W + PAD;
        let width = w_closed + (w_open - w_closed) * tg;
        let height =
            (providers_h + PAD * 2.0) + (card_h + PAD * 2.0 - providers_h - PAD * 2.0) * tg;
        let left = button.right() + 10.0;
        let bottom = button.bottom() + 4.0;
        let full = Rect::from_min_max(pos2(left, bottom - height), pos2(left + width, bottom));
        // slides out from behind the button
        let shift = -(1.0 - t) * (width * 0.6);
        let rect = full.translate(vec2(shift, 0.0));
        let clip = Rect::from_min_max(
            pos2(button.right() + 2.0, ctx.content_rect().top()),
            ctx.content_rect().max,
        );

        let mut clicked_inside = false;
        egui::Area::new(Id::unique("videx-login-area"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_clip_rect(clip);
                ui.set_opacity(t);
                let (_, bg) = ui.allocate_exact_size(rect.size(), Sense::click());
                clicked_inside |= bg.clicked();
                let painter = ui.painter();
                painter.rect(
                    rect,
                    CornerRadius::same(22),
                    p.base,
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );

                // the providers, bottom-left: Discord above Telegram
                let tg_rect = Rect::from_min_size(
                    pos2(rect.left() + PAD, rect.bottom() - PAD - PROVIDER.y),
                    PROVIDER,
                );
                let dc_rect = tg_rect.translate(vec2(0.0, -(PROVIDER.y + 8.0)));
                discord_ui(ui, dc_rect);
                if telegram_ui(ui, tg_rect, self.telegram) {
                    self.telegram = !self.telegram;
                    if self.telegram {
                        self.start_qr(ctx);
                    } else {
                        self.qr_job = None;
                    }
                }

                // the Telegram card, in the right corner
                if tg > 0.0 {
                    let card = Rect::from_min_size(
                        pos2(rect.right() - PAD - CARD_W, rect.bottom() - PAD - card_h),
                        vec2(CARD_W, card_h),
                    )
                    .translate(vec2(-(1.0 - tg) * 40.0, 0.0));
                    let prev = ui.opacity();
                    ui.set_opacity(prev * tg);
                    self.card_ui(ui, card);
                    ui.set_opacity(prev);
                }
            });

        // the neon glows: keep drawing while the panel is open
        if self.telegram || t < 1.0 || tg > 0.0 && tg < 1.0 {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        // a click elsewhere or Esc closes it
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !full.contains(pos) && !button.contains(pos))
        });
        if self.open
            && !clicked_inside
            && (outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
        {
            self.open = false;
            self.stop();
        }
    }

    fn card_ui(&mut self, ui: &mut egui::Ui, card: Rect) {
        let p = pal(ui.ctx());
        let painter = ui.painter().clone();
        painter.rect(
            card,
            CornerRadius::same(18),
            if p.dark {
                Color32::from_rgb(10, 10, 12)
            } else {
                Color32::from_rgb(20, 20, 24)
            },
            Stroke::new(1.0, alpha(NEON, 0.35)),
            StrokeKind::Inside,
        );
        // the QR code on white
        let qr_rect = Rect::from_min_size(
            pos2(card.center().x - QR_SIDE / 2.0, card.top() + PAD),
            Vec2::splat(QR_SIDE),
        );
        painter.rect_filled(qr_rect, CornerRadius::same(14), Color32::WHITE);
        match (&self.qr_url, &self.saved) {
            (_, Some(s)) if self.close_at.is_some() => {
                painter.text(
                    qr_rect.center(),
                    Align2::CENTER_CENTER,
                    format!("✔\n{}", short_name(&s.account)),
                    medium(18.0),
                    Color32::from_rgb(8, 145, 178),
                );
            }
            (Some(url), _) => {
                if self.qr_tex.as_ref().map(|(u, _)| u != url).unwrap_or(true) {
                    self.qr_tex = qr_texture(ui.ctx(), url).map(|t| (url.clone(), t));
                }
                if let Some((_, tex)) = &self.qr_tex {
                    let inner = qr_rect.shrink(10.0);
                    painter.image(
                        tex.id(),
                        inner,
                        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
            (None, _) => {
                painter.text(
                    qr_rect.center(),
                    Align2::CENTER_CENTER,
                    "…",
                    medium(22.0),
                    Color32::from_rgb(8, 145, 178),
                );
            }
        }
        let mut y = qr_rect.bottom() + 12.0;
        painter.text(
            pos2(card.center().x, y + 10.0),
            Align2::CENTER_CENTER,
            "Auth via Telegram",
            medium(BODY),
            Color32::from_rgb(235, 235, 240),
        );
        y += 22.0 + 8.0;
        // the sign-in without a phone
        let b = Rect::from_center_size(
            pos2(card.center().x, y + 18.0),
            vec2(CARD_W - 2.0 * PAD, 36.0),
        );
        let busy = self.browser_job.is_some();
        let r = ui.interact(b, Id::unique("videx-login-browser"), Sense::click());
        let hover = r.hovered() && !busy;
        painter.rect_filled(
            b,
            CornerRadius::same(18),
            if hover {
                alpha(NEON, 0.30)
            } else {
                alpha(NEON, 0.18)
            },
        );
        painter.rect_stroke(
            b,
            CornerRadius::same(18),
            Stroke::new(1.0, alpha(NEON, if hover { 0.9 } else { 0.6 })),
            StrokeKind::Inside,
        );
        painter.text(
            b.center(),
            Align2::CENTER_CENTER,
            if busy {
                "Waiting for the browser…"
            } else {
                "Sign in"
            },
            medium(BODY),
            NEON_CORE,
        );
        let r = r.on_hover_text("Sign in in this computer's browser, without the QR code");
        if r.clicked() {
            match (&self.browser_job, &self.browser_url) {
                (Some(_), Some(u)) => {
                    let _ = account::open_browser(u);
                }
                (Some(_), None) => {}
                (None, _) => self.start_browser(ui.ctx()),
            }
        }
        y += 36.0 + 8.0;
        // what is going on
        let (err, text) = match &self.message {
            Some((e, m)) => (*e, m.clone()),
            None if busy => (
                false,
                "Confirm on Telegram's page in the browser.".to_string(),
            ),
            None => (false, "Scan with your phone's camera.".to_string()),
        };
        let galley = painter.layout(
            text,
            FontId::proportional(12.0),
            if err {
                Color32::from_rgb(248, 113, 113)
            } else {
                Color32::from_rgb(161, 161, 170)
            },
            CARD_W - 2.0 * PAD,
        );
        painter.galley(
            pos2(card.center().x - galley.size().x / 2.0, y),
            galley,
            Color32::WHITE,
        );
    }

    fn start_qr(&mut self, ctx: &egui::Context) {
        self.message = None;
        self.qr_url = None;
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || qr_loop(&tx, &c, &ctx2));
        self.qr_job = Some(Job {
            rx,
            cancel,
            browser: false,
        });
    }

    fn start_browser(&mut self, ctx: &egui::Context) {
        self.message = None;
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = account::login(
                |url| {
                    let _ = tx.send(Msg::Url(url.to_string()));
                    let _ = account::open_browser(url);
                    ctx2.request_repaint();
                },
                &c,
            );
            let _ = tx.send(Msg::Done(r));
            ctx2.request_repaint();
        });
        self.browser_job = Some(Job {
            rx,
            cancel,
            browser: true,
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let mut msgs = Vec::new();
        for job in [&self.qr_job, &self.browser_job].into_iter().flatten() {
            while let Ok(m) = job.rx.try_recv() {
                msgs.push((job.browser, m));
            }
        }
        for (browser, m) in msgs {
            match m {
                Msg::Qr(u) => self.qr_url = Some(u),
                Msg::Url(u) => self.browser_url = Some(u),
                Msg::Done(r) => {
                    if browser {
                        self.browser_job = None;
                        self.browser_url = None;
                    } else {
                        self.qr_job = None;
                    }
                    match r {
                        Ok(s) => {
                            self.saved = Some(s);
                            self.message = None;
                            // the other way is not needed any more
                            self.qr_job = None;
                            self.browser_job = None;
                            self.close_at = Some(Instant::now() + Duration::from_millis(1400));
                            ctx.request_repaint_after(Duration::from_millis(1450));
                        }
                        Err(e) => {
                            // a cancelled browser sign-in is not news
                            if !(browser && e.contains("cancelled") && !self.open) {
                                self.message = Some((true, e));
                            }
                            // the QR code goes on: show a fresh one
                            if !browser && self.open && self.telegram {
                                self.start_qr(ctx);
                                if let Some(m) = &mut self.message {
                                    m.1.push_str(" A new QR code is shown.");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The QR code's life: a new one every 10 minutes, asking the site every
/// two seconds whether the phone has signed in.
fn qr_loop(tx: &Sender<Msg>, cancel: &AtomicBool, ctx: &egui::Context) {
    'outer: loop {
        let qr = match QrLogin::new() {
            Ok(q) => q,
            Err(e) => {
                let _ = tx.send(Msg::Done(Err(e)));
                ctx.request_repaint();
                return;
            }
        };
        let _ = tx.send(Msg::Qr(qr.url.clone()));
        ctx.request_repaint();
        loop {
            let next = Instant::now() + account::QR_POLL;
            while Instant::now() < next {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if qr.expired() {
                continue 'outer;
            }
            match qr.poll() {
                Ok(None) => {}
                Ok(Some(s)) => {
                    let _ = tx.send(Msg::Done(Ok(s)));
                    ctx.request_repaint();
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Msg::Done(Err(e)));
                    ctx.request_repaint();
                    return;
                }
            }
        }
    }
}

fn qr_texture(ctx: &egui::Context, url: &str) -> Option<egui::TextureHandle> {
    let code = qrcodegen::QrCode::encode_text(url, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = code.size() as usize;
    let scale = 6;
    let side = n * scale;
    let mut px = vec![Color32::WHITE; side * side];
    for y in 0..n {
        for x in 0..n {
            if code.get_module(x as i32, y as i32) {
                for dy in 0..scale {
                    let row = (y * scale + dy) * side;
                    for dx in 0..scale {
                        px[row + x * scale + dx] = Color32::from_rgb(9, 9, 11);
                    }
                }
            }
        }
    }
    let img = egui::ColorImage::new([side, side], px);
    Some(ctx.load_texture("videx-login-qr", img, egui::TextureOptions::NEAREST))
}

fn short_name(a: &account::Account) -> String {
    let name = if a.name.is_empty() {
        &a.telegram.name
    } else {
        &a.name
    };
    match name.split_whitespace().next() {
        Some(first) => first.to_string(),
        None if !a.telegram.username.is_empty() => format!("@{}", a.telegram.username),
        None => "Account".into(),
    }
}

/// Discord: coming later, grey.
fn discord_ui(ui: &mut egui::Ui, rect: Rect) {
    let p = pal(ui.ctx());
    let r = ui
        .interact(rect, Id::unique("videx-login-discord"), Sense::hover())
        .on_hover_text("Discord sign-in is coming later");
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
    }
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(14),
        if p.dark {
            Color32::from_rgb(58, 58, 64)
        } else {
            Color32::from_rgb(214, 214, 218)
        },
    );
    painter.text(
        pos2(rect.left() + 18.0, rect.center().y),
        Align2::LEFT_CENTER,
        "Discord",
        medium(BODY + 1.0),
        if p.dark {
            Color32::from_rgb(140, 140, 148)
        } else {
            Color32::from_rgb(120, 120, 128)
        },
    );
    painter.text(
        pos2(rect.right() - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        "unavailable",
        FontId::proportional(SECONDARY - 1.0),
        if p.dark {
            Color32::from_rgb(110, 110, 118)
        } else {
            Color32::from_rgb(140, 140, 148)
        },
    );
}

/// Telegram, with a neon label. True when clicked.
fn telegram_ui(ui: &mut egui::Ui, rect: Rect, selected: bool) -> bool {
    let r = ui.interact(
        rect,
        Id::unique("videx-login-telegram-button"),
        Sense::click(),
    );
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let time = ui.input(|i| i.time) as f32;
    let flicker = 0.86 + 0.14 * (time * 2.2).sin();
    let painter = ui.painter();
    let fill = Color32::from_rgb(8, 22, 28);
    painter.rect_filled(rect, CornerRadius::same(14), fill);
    let edge = if selected || r.hovered() { 0.85 } else { 0.45 };
    painter.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.2, alpha(NEON, edge * flicker)),
        StrokeKind::Inside,
    );
    if selected {
        // a soft glow around the button
        for (i, a) in [(3.0, 0.10), (6.0, 0.05)] {
            painter.rect_stroke(
                rect.expand(i),
                CornerRadius::same(14 + i as u8),
                Stroke::new(2.0, alpha(NEON, a * flicker)),
                StrokeKind::Outside,
            );
        }
    }
    neon_text(
        painter,
        pos2(rect.left() + 18.0, rect.center().y),
        "Telegram",
        medium(BODY + 3.0),
        flicker,
    );
    // an arrow: the card opens to the right
    let ax = rect.right() - 18.0;
    let c = rect.center().y;
    let st = Stroke::new(1.6, alpha(NEON, 0.8 * flicker));
    // ">" while closed, "<" while open
    let d = if selected { -1.0 } else { 1.0 };
    painter.line_segment([pos2(ax - 2.5 * d, c - 5.0), pos2(ax + 2.5 * d, c)], st);
    painter.line_segment([pos2(ax + 2.5 * d, c), pos2(ax - 2.5 * d, c + 5.0)], st);
    r.clicked()
}

/// Text that glows: layers of the colour around a bright core.
fn neon_text(painter: &egui::Painter, left_center: Pos2, text: &str, font: FontId, flicker: f32) {
    let galley = painter.layout_no_wrap(text.to_string(), font.clone(), NEON);
    let pos = pos2(left_center.x, left_center.y - galley.size().y / 2.0);
    for (spread, a) in [(3.5_f32, 0.07_f32), (2.2, 0.12), (1.1, 0.24)] {
        for k in 0..8 {
            let ang = k as f32 * std::f32::consts::FRAC_PI_4;
            let off = vec2(ang.cos(), ang.sin()) * spread;
            painter.galley_with_override_text_color(
                pos + off,
                galley.clone(),
                alpha(NEON, a * flicker),
            );
        }
    }
    painter.galley_with_override_text_color(pos, galley.clone(), NEON);
    // the hot core, a little narrower
    let core = painter.layout_no_wrap(text.to_string(), font, NEON_CORE);
    painter.galley(pos, core, NEON_CORE);
}
