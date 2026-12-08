//! Markdown as the model writes it, drawn with egui: headings, bold, italic,
//! strikethrough, inline code, links, lists (nested, numbered, tasks), code
//! blocks, quotes, rules and tables. Text stays selectable.

use crate::gui::{Pal, medium};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Stroke, TextFormat,
    text::LayoutJob,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Draws `text` as markdown at body size `size`, in `color`.
pub fn show(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, p: &Pal) {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    let events: Vec<Event> = Parser::new_ext(text, opts).collect();
    let mut r = Renderer {
        size,
        color,
        p,
        job: LayoutJob::default(),
        bold: 0,
        italic: 0,
        strike: 0,
        link: 0,
        heading: None,
        lists: vec![],
        quote: 0,
        code: None,
        table: None,
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for e in events {
            r.event(ui, e);
        }
        r.flush(ui);
    });
}

struct Table {
    align: Vec<Alignment>,
    rows: Vec<Vec<LayoutJob>>,
    head: usize,
}

struct Renderer<'p> {
    size: f32,
    color: Color32,
    p: &'p Pal,
    job: LayoutJob,
    bold: u32,
    italic: u32,
    strike: u32,
    link: u32,
    heading: Option<HeadingLevel>,
    /// Open lists: the number of the next item (None for bullets).
    lists: Vec<Option<u64>>,
    quote: u32,
    code: Option<String>,
    table: Option<Table>,
}

impl Renderer<'_> {
    fn format(&self, code: bool) -> TextFormat {
        let size = match self.heading {
            Some(HeadingLevel::H1) => self.size * 1.5,
            Some(HeadingLevel::H2) => self.size * 1.3,
            Some(HeadingLevel::H3) => self.size * 1.15,
            Some(_) => self.size * 1.05,
            None => self.size,
        };
        let mut f = TextFormat {
            font_id: if code {
                FontId::monospace(size * 0.92)
            } else if self.bold > 0 || self.heading.is_some() {
                medium(size)
            } else {
                FontId::new(size, FontFamily::Proportional)
            },
            color: if self.link > 0 {
                self.p.accent
            } else if self.quote > 0 {
                self.p.text2
            } else {
                self.color
            },
            italics: self.italic > 0,
            ..Default::default()
        };
        if code {
            f.background = self.p.code;
        }
        if self.strike > 0 {
            f.strikethrough = Stroke::new(1.0, f.color);
        }
        if self.link > 0 {
            f.underline = Stroke::new(1.0, self.p.accent);
        }
        f
    }

    fn push(&mut self, s: &str, code: bool) {
        let f = self.format(code);
        if let Some(t) = &mut self.table {
            if let Some(row) = t.rows.last_mut()
                && let Some(cell) = row.last_mut()
            {
                cell.append(s, 0.0, f);
            }
            return;
        }
        self.job.append(s, 0.0, f);
    }

    /// Draws the text gathered so far as one paragraph.
    fn flush(&mut self, ui: &mut egui::Ui) {
        if self.job.text.is_empty() {
            return;
        }
        let mut job = std::mem::take(&mut self.job);
        job.wrap.max_width = ui.available_width();
        let indent = self.lists.len() as f32 * 18.0 + self.quote as f32 * 12.0;
        let quote = self.quote > 0;
        let p = self.p;
        ui.horizontal(|ui| {
            ui.add_space(indent);
            if quote {
                let (r, _) = ui.allocate_exact_size(egui::vec2(3.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 1.0, p.border);
            }
            ui.add(egui::Label::new(job).selectable(true).wrap());
        });
    }

    fn event(&mut self, ui: &mut egui::Ui, e: Event) {
        match e {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    self.flush(ui);
                    self.heading = Some(level);
                }
                Tag::BlockQuote(_) => {
                    self.flush(ui);
                    self.quote += 1;
                }
                Tag::CodeBlock(kind) => {
                    self.flush(ui);
                    let _ = matches!(kind, CodeBlockKind::Fenced(_));
                    self.code = Some(String::new());
                }
                Tag::List(start) => {
                    self.flush(ui);
                    self.lists.push(start);
                }
                Tag::Item => {
                    self.flush(ui);
                    let mark = match self.lists.last_mut() {
                        Some(Some(n)) => {
                            let m = format!("{n}. ");
                            *n += 1;
                            m
                        }
                        _ => "•  ".to_string(),
                    };
                    let f = TextFormat {
                        font_id: FontId::new(self.size, FontFamily::Proportional),
                        color: self.p.text3,
                        ..Default::default()
                    };
                    self.job.append(&mark, 0.0, f);
                }
                Tag::Emphasis => self.italic += 1,
                Tag::Strong => self.bold += 1,
                Tag::Strikethrough => self.strike += 1,
                Tag::Link { .. } => self.link += 1,
                Tag::Table(align) => {
                    self.flush(ui);
                    self.table = Some(Table {
                        align,
                        rows: vec![],
                        head: 0,
                    });
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = &mut self.table {
                        t.rows.push(vec![]);
                    }
                    if matches!(tag, Tag::TableHead) {
                        self.bold += 1;
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = &mut self.table
                        && let Some(r) = t.rows.last_mut()
                    {
                        r.push(LayoutJob::default());
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => self.flush(ui),
                TagEnd::Heading(_) => {
                    self.flush(ui);
                    self.heading = None;
                }
                TagEnd::BlockQuote(_) => {
                    self.flush(ui);
                    self.quote = self.quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    let code = self.code.take().unwrap_or_default();
                    code_block(ui, code.trim_end_matches('\n'), self.size, self.p);
                }
                TagEnd::List(_) => {
                    self.flush(ui);
                    self.lists.pop();
                }
                TagEnd::Item => self.flush(ui),
                TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
                TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
                TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
                TagEnd::Link => self.link = self.link.saturating_sub(1),
                TagEnd::TableHead => {
                    self.bold = self.bold.saturating_sub(1);
                    if let Some(t) = &mut self.table {
                        t.head = t.rows.len();
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = self.table.take() {
                        table(ui, t, self.p);
                    }
                }
                _ => {}
            },
            Event::Text(s) => {
                if let Some(c) = &mut self.code {
                    c.push_str(&s);
                } else {
                    self.push(&s, false);
                }
            }
            Event::Code(s) => self.push(&s, true),
            Event::SoftBreak => self.push(" ", false),
            Event::HardBreak => self.push("\n", false),
            Event::Rule => {
                self.flush(ui);
                ui.separator();
            }
            Event::TaskListMarker(done) => self.push(if done { "☑ " } else { "☐ " }, false),
            Event::Html(s) | Event::InlineHtml(s) => self.push(&s, false),
            _ => {}
        }
    }
}

fn code_block(ui: &mut egui::Ui, code: &str, size: f32, p: &Pal) {
    Frame::new()
        .fill(p.code)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt(code.len() ^ code.as_ptr() as usize)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(code)
                                .font(FontId::monospace(size * 0.9))
                                .color(p.text),
                        )
                        .selectable(true)
                        .extend(),
                    );
                });
        });
}

fn table(ui: &mut egui::Ui, t: Table, p: &Pal) {
    Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            egui::Grid::new(ui.next_auto_id())
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for row in t.rows {
                        for (i, cell) in row.into_iter().enumerate() {
                            let right = matches!(t.align.get(i), Some(Alignment::Right));
                            if right {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| ui.add(egui::Label::new(cell).selectable(true)),
                                );
                            } else {
                                ui.add(egui::Label::new(cell).selectable(true));
                            }
                        }
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use pulldown_cmark::{Event, Options, Parser, Tag};

    #[test]
    fn the_parser_sees_what_the_model_writes() {
        let md = "## Что изменено\n- **scripts/hero.tdsl** — `vy > 0`\n\n```\ncode\n```\n|a|b|\n|-|-|\n|1|2|";
        let mut o = Options::empty();
        o.insert(Options::ENABLE_TABLES);
        let ev: Vec<_> = Parser::new_ext(md, o).collect();
        assert!(ev.iter().any(|e| matches!(e, Event::Start(Tag::Strong))));
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::Code(c) if c.as_ref() == "vy > 0"))
        );
        assert!(ev.iter().any(|e| matches!(e, Event::Start(Tag::Table(_)))));
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::Start(Tag::CodeBlock(_))))
        );
    }
}
