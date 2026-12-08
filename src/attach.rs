//! What the person attaches to a message: pictures (sent to a model that sees
//! them), files (text files are sent as their content, others by name only)
//! and long pasted text (kept out of the input field, sent like a file).

/// Files longer than this are cut before they go to the model.
const MAX_TEXT: usize = 200_000;
/// Pasted text this long becomes an attachment instead of filling the input.
pub const PASTE_AS_ATTACHMENT: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Image,
    File,
    Text,
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub kind: Kind,
    /// The file's name ("Pasted text" for text).
    pub name: String,
    /// Size of the original, in bytes.
    pub size: usize,
    /// The picture as PNG (pictures only).
    pub png: Vec<u8>,
    /// The content, when it is text (text files and pasted text).
    pub text: Option<String>,
}

const IMAGE_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "tga", "tif", "tiff",
];

impl Attachment {
    /// A file from disk or dropped on the window.
    pub fn from_file(path: &str, bytes: &[u8]) -> Attachment {
        let name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
        if (IMAGE_EXT.contains(&ext.as_str()) || image::guess_format(bytes).is_ok())
            && let Ok(img) = image::load_from_memory(bytes)
        {
            let mut png = std::io::Cursor::new(Vec::new());
            if img.write_to(&mut png, image::ImageFormat::Png).is_ok() {
                return Attachment {
                    kind: Kind::Image,
                    name,
                    size: bytes.len(),
                    png: png.into_inner(),
                    text: None,
                };
            }
        }
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|t| !t.contains('\0'))
            .map(String::from);
        Attachment {
            kind: Kind::File,
            name,
            size: bytes.len(),
            png: vec![],
            text,
        }
    }

    pub fn pasted(text: String) -> Attachment {
        Attachment {
            kind: Kind::Text,
            name: "Pasted text".into(),
            size: text.len(),
            png: vec![],
            text: Some(text),
        }
    }

    /// The first line of the content, for a card.
    pub fn preview(&self) -> String {
        let line = self
            .text
            .as_deref()
            .unwrap_or("")
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        let mut s: String = line.chars().take(60).collect();
        if line.chars().count() > 60 {
            s.push('…');
        }
        s
    }

    /// "12 KB · md", "3 400 chars", "binary".
    pub fn caption(&self) -> String {
        match self.kind {
            Kind::Image => size(self.size),
            Kind::Text => format!(
                "{} lines · {}",
                self.text.as_deref().map(|t| t.lines().count()).unwrap_or(0),
                size(self.size)
            ),
            Kind::File => {
                let ext = self
                    .name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_uppercase())
                    .unwrap_or_else(|| "FILE".into());
                if self.text.is_some() {
                    format!("{ext} · {}", size(self.size))
                } else {
                    format!("{ext} · {} · binary", size(self.size))
                }
            }
        }
    }

    /// How the attachment reaches the model, inside the message text.
    fn for_model(&self) -> Option<String> {
        match (self.kind, &self.text) {
            (Kind::Image, _) => None,
            (_, Some(t)) => {
                let mut body = t.clone();
                let mut note = "";
                if body.len() > MAX_TEXT {
                    let mut cut = MAX_TEXT;
                    while !body.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    body.truncate(cut);
                    note = "\n[cut: the rest is not shown]";
                }
                let attr = if self.kind == Kind::Text {
                    "pasted text".to_string()
                } else {
                    format!("file \"{}\"", self.name)
                };
                Some(format!("<attached {attr}>\n{body}{note}\n</attached>"))
            }
            (_, None) => Some(format!(
                "<attached file \"{}\">[a binary file of {}; its content is not readable as text]</attached>",
                self.name,
                size(self.size)
            )),
        }
    }
}

pub fn size(n: usize) -> String {
    if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / (1 << 20) as f64)
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

/// The message for the model: the person's text with the files and pasted
/// text after it, and the pictures apart.
pub fn compose(text: &str, atts: &[Attachment]) -> (String, Vec<Vec<u8>>) {
    let mut out = text.to_string();
    for a in atts {
        if let Some(block) = a.for_model() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&block);
        }
    }
    let images = atts
        .iter()
        .filter(|a| a.kind == Kind::Image)
        .map(|a| a.png.clone())
        .collect();
    (out, images)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_text_and_pictures() {
        let txt = Attachment::from_file("/x/notes.md", b"# Plan\nship it");
        assert_eq!(txt.kind, Kind::File);
        assert_eq!(txt.preview(), "# Plan");
        let bin = Attachment::from_file("blob.bin", &[0, 1, 2, 3]);
        assert!(bin.text.is_none());
        assert!(bin.caption().ends_with("binary"));
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let pic = Attachment::from_file("a.png", png.get_ref());
        assert_eq!(pic.kind, Kind::Image);
        let (msg, imgs) = compose("look", &[txt, bin, pic, Attachment::pasted("long".into())]);
        assert!(msg.starts_with("look\n\n<attached file \"notes.md\">\n# Plan"));
        assert!(msg.contains("binary file of 4 B"));
        assert!(msg.contains("<attached pasted text>\nlong"));
        assert_eq!(imgs.len(), 1);
    }
}
