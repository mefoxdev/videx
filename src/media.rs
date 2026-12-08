//! What videx shows and plays by itself, without plugins: pictures (PNG, JPEG,
//! GIF with its animation, WebP, BMP, ICO, TIFF, TGA, QOI and Vimg's .vimg
//! with its frames and animations) and sounds (WAV, MP3, OGG/Vorbis, FLAC,
//! AAC/M4A, ALAC and Vtune's .vtune, synthesized here).
//!
//! Sound goes out through the desktop's player (pw-cat, paplay or aplay): the
//! samples are decoded here and fed to it, so videx needs no audio library
//! at build time.

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_AUDIO_SECONDS: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Audio,
    Text,
}

const IMAGES: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "tga", "qoi", "vimg",
];
const AUDIO: &[&str] = &[
    "wav", "mp3", "ogg", "oga", "flac", "m4a", "aac", "mp4", "mka", "vtune",
];

pub fn kind_of(path: &Path) -> Kind {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if IMAGES.contains(&ext.as_str()) {
        Kind::Image
    } else if AUDIO.contains(&ext.as_str()) {
        Kind::Audio
    } else {
        Kind::Text // decided again from the bytes when the file is opened
    }
}

/// A picture: its frames (RGBA) and the animations over them.
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub frames: Vec<Vec<u8>>,
    /// (name, frame indices, ms per step); a GIF has one, of its own timing.
    pub anims: Vec<(String, Vec<usize>, Vec<u32>)>,
    pub info: String,
}

pub fn load_picture(path: &Path) -> Result<Picture, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "vimg" {
        let d = crate::vimg::parse(&data)?;
        let frames: Vec<Vec<u8>> = (0..d.frames.len()).map(|i| d.flatten(i)).collect();
        let anims = d
            .anims
            .iter()
            .map(|a| (a.name.clone(), a.frames.clone(), vec![a.ms; a.frames.len()]))
            .collect();
        let layers: usize = d.frames.iter().map(|f| f.layers.len()).sum();
        return Ok(Picture {
            info: format!(
                "Vimg {}×{} · {} frame(s) · {} layer(s) · {} colors · {} animation(s)",
                d.w,
                d.h,
                d.frames.len(),
                layers,
                d.palette.len(),
                d.anims.len()
            ),
            w: d.w,
            h: d.h,
            frames,
            anims,
        });
    }
    if ext == "gif" {
        use image::AnimationDecoder;
        let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&data))
            .map_err(|e| e.to_string())?;
        let frames: Vec<image::Frame> = dec
            .into_frames()
            .take(1024)
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        if frames.len() > 1 {
            let (w, h) = frames[0].buffer().dimensions();
            let ms: Vec<u32> = frames
                .iter()
                .map(|f| {
                    let (n, d) = f.delay().numer_denom_ms();
                    (n / d.max(1)).max(20)
                })
                .collect();
            let n = frames.len();
            return Ok(Picture {
                info: format!("GIF {w}×{h} · {n} frames"),
                w: w as usize,
                h: h as usize,
                frames: frames
                    .into_iter()
                    .map(|f| f.into_buffer().into_raw())
                    .collect(),
                anims: vec![("animation".into(), (0..n).collect(), ms)],
            });
        }
    }
    let img = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(Picture {
        info: format!("{} {w}×{h}", ext.to_uppercase()),
        w: w as usize,
        h: h as usize,
        frames: vec![rgba.into_raw()],
        anims: vec![],
    })
}

/// Decoded sound: interleaved samples in -1..1.
pub struct Sound {
    pub samples: Arc<Vec<f32>>,
    pub channels: usize,
    pub rate: usize,
    pub info: String,
    /// The loudness of the sound in 600 steps, for drawing it.
    pub peaks: Vec<f32>,
}

impl Sound {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / (self.channels * self.rate).max(1) as f64
    }
}

pub fn load_sound(path: &Path) -> Result<Sound, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let (samples, channels, rate, info) = if ext == "vtune" {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        let song = crate::vtune::parse(&data)?;
        let rate = 44100;
        let pcm = song.render(rate)?;
        let info = format!(
            "Vtune “{}” · {} BPM · {:.1} s · {} channel(s) ({}) · {} pattern(s){}",
            song.title,
            song.bpm,
            song.seconds(),
            song.channels.len(),
            song.channels
                .iter()
                .map(|c| if c.name.is_empty() {
                    c.wave.clone()
                } else {
                    format!("{} {}", c.name, c.wave)
                })
                .collect::<Vec<_>>()
                .join(", "),
            song.patterns.len(),
            if song.r#loop { " · loops" } else { "" }
        );
        (pcm, 1, rate, info)
    } else {
        decode(path)?
    };
    let peaks = peaks(&samples, channels, 600);
    Ok(Sound {
        samples: Arc::new(samples),
        channels,
        rate,
        info,
        peaks,
    })
}

fn decode(path: &Path) -> Result<(Vec<f32>, usize, usize, String), String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = path.extension() {
        hint.with_extension(&e.to_string_lossy());
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("not a sound videx can read: {e}"))?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or("the file has no sound track")?
        .clone();
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("cannot decode it: {e}"))?;
    let rate = track.codec_params.sample_rate.unwrap_or(44100) as usize;
    let mut channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2)
        .max(1);
    let limit = MAX_AUDIO_SECONDS * rate * channels;
    let mut out: Vec<f32> = vec![];
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track.id {
            continue;
        }
        let Ok(buf) = dec.decode(&packet) else {
            continue; // a damaged packet: go on with the next
        };
        channels = buf.spec().channels.count().max(1);
        let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, *buf.spec());
        sb.copy_interleaved_ref(buf);
        out.extend_from_slice(sb.samples());
        if out.len() > limit {
            out.truncate(limit);
            break;
        }
    }
    let codec = symphonia::default::get_codecs()
        .get_codec(track.codec_params.codec)
        .map(|c| c.short_name.to_uppercase())
        .unwrap_or_default();
    let info = format!(
        "{codec} · {rate} Hz · {}",
        if channels == 1 {
            "mono".to_string()
        } else {
            format!("{channels} channels")
        }
    );
    Ok((out, channels, rate, info))
}

fn peaks(s: &[f32], channels: usize, n: usize) -> Vec<f32> {
    let frames = s.len() / channels.max(1);
    if frames == 0 {
        return vec![];
    }
    let step = frames.div_ceil(n).max(1);
    (0..frames)
        .step_by(step)
        .map(|f| {
            let end = (f + step).min(frames);
            s[f * channels..end * channels]
                .iter()
                .fold(0f32, |m, v| m.max(v.abs()))
        })
        .collect()
}

/// Plays a sound through the desktop's player.
pub struct Player {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    started: Instant,
    from: f64,
    length: f64,
    looping: bool,
    pub error: Arc<Mutex<Option<String>>>,
}

/// The first player program that is on this computer.
fn player_command(rate: usize, channels: usize) -> Option<Command> {
    let has = |p: &str| crate::native::which(p).is_some();
    let (r, c) = (rate.to_string(), channels.to_string());
    if has("pw-cat") {
        let mut cmd = Command::new("pw-cat");
        cmd.args([
            "--playback",
            "--format",
            "s16",
            "--rate",
            &r,
            "--channels",
            &c,
            "-",
        ]);
        return Some(cmd);
    }
    if has("paplay") {
        let mut cmd = Command::new("paplay");
        cmd.args([
            "--raw",
            "--format=s16le",
            &format!("--rate={r}"),
            &format!("--channels={c}"),
        ]);
        return Some(cmd);
    }
    if has("aplay") {
        let mut cmd = Command::new("aplay");
        cmd.args(["-q", "-t", "raw", "-f", "S16_LE", "-r", &r, "-c", &c]);
        return Some(cmd);
    }
    None
}

impl Player {
    /// Starts playing at `from` seconds; `looping` starts it again at the end.
    pub fn start(s: &Sound, from: f64, looping: bool) -> Result<Player, String> {
        let mut cmd = player_command(s.rate, s.channels)
            .ok_or("no sound player found (pw-cat, paplay or aplay)")?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start the player: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("the player has no input")?;
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let samples = s.samples.clone();
        let ch = s.channels;
        let first = ((from * s.rate as f64) as usize * ch).min(samples.len());
        let (stop2, err2) = (stop.clone(), error.clone());
        std::thread::spawn(move || {
            let mut pos = first;
            let chunk = 4096 * ch;
            let mut buf = Vec::with_capacity(chunk * 2);
            loop {
                if stop2.load(Ordering::Relaxed) {
                    break;
                }
                if pos >= samples.len() {
                    if looping && !samples.is_empty() {
                        pos = 0;
                    } else {
                        break;
                    }
                }
                let end = (pos + chunk).min(samples.len());
                buf.clear();
                for &v in &samples[pos..end] {
                    buf.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                }
                if let Err(e) = stdin.write_all(&buf) {
                    if !stop2.load(Ordering::Relaxed) {
                        *err2.lock().unwrap() = Some(format!("the player stopped: {e}"));
                    }
                    break;
                }
                pos = end;
            }
        });
        Ok(Player {
            stop,
            child: Arc::new(Mutex::new(Some(child))),
            started: Instant::now(),
            from,
            length: s.seconds(),
            looping,
            error,
        })
    }

    /// Where it is, in seconds (the player buffers a little ahead).
    pub fn position(&self) -> f64 {
        let t = self.from + self.started.elapsed().as_secs_f64();
        if self.looping && self.length > 0.0 {
            t % self.length
        } else {
            t.min(self.length)
        }
    }

    pub fn finished(&self) -> bool {
        if self.looping {
            return false;
        }
        if let Some(c) = self.child.lock().unwrap().as_mut()
            && let Ok(Some(_)) = c.try_wait()
        {
            return true;
        }
        self.started.elapsed() > Duration::from_secs_f64((self.length - self.from).max(0.0) + 1.0)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_of(Path::new("a/hero.VIMG")), Kind::Image);
        assert_eq!(kind_of(Path::new("music/theme.vtune")), Kind::Audio);
        assert_eq!(kind_of(Path::new("s.ogg")), Kind::Audio);
        assert_eq!(kind_of(Path::new("scripts/hero.tdsl")), Kind::Text);
    }

    #[test]
    fn decodes_a_wav_and_draws_its_peaks() {
        let d = std::env::temp_dir().join(format!("videx-media-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("beep.wav");
        // 0.1 s of a 440 Hz square, 8 kHz mono 16-bit
        let rate = 8000u32;
        let n = 800u32;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + n * 2).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(n * 2).to_le_bytes());
        for i in 0..n {
            let v: i16 = if (i / 9) % 2 == 0 { 16000 } else { -16000 };
            w.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&p, w).unwrap();
        let s = load_sound(&p).unwrap();
        assert_eq!((s.channels, s.rate), (1, 8000));
        assert!((s.seconds() - 0.1).abs() < 0.01, "{}", s.seconds());
        assert!(s.peaks.iter().all(|&v| (v - 0.488).abs() < 0.01));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn loads_a_vimg_picture() {
        let d = std::env::temp_dir().join(format!("videx-media2-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("hero.vimg");
        std::fs::write(&p, crate::vimg::tests_sample()).unwrap();
        let pic = load_picture(&p).unwrap();
        assert_eq!((pic.w, pic.h, pic.frames.len()), (2, 1, 2));
        assert_eq!(pic.anims.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
