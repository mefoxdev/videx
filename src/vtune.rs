//! `.vtune`, the chiptune format of Vtune (vide-formats/vtune, version 1), and
//! its synthesizer: a port of ViDE's vtsynth (itself Vtune's), so a song sounds
//! here as it does in Vtune and in the game. One row is a sixteenth note
//! (15/BPM s); waves sine, square (with duty), triangle, saw and noise; ADSR
//! envelopes; glides between joined notes; one master gain for the song.

use serde::Deserialize;

pub const MAX_SECONDS: usize = 600;
const MASTER_GAIN: f32 = 0.8;
const MIN_ATTACK_MS: f64 = 1.0;
const MIN_RELEASE_MS: f64 = 2.0;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Envelope {
    #[serde(rename = "a")]
    pub attack: i64,
    #[serde(rename = "d")]
    pub decay: i64,
    #[serde(rename = "s")]
    pub sustain: i64,
    #[serde(rename = "r")]
    pub release: i64,
}

const DEFAULT_ENV: Envelope = Envelope {
    attack: 5,
    decay: 0,
    sustain: 100,
    release: 60,
};

#[derive(Clone, Debug, Deserialize)]
pub struct Channel {
    #[serde(default)]
    pub name: String,
    pub wave: String,
    pub volume: i64,
    #[serde(default)]
    pub duty: i64,
    #[serde(default)]
    pub env: Option<Envelope>,
    #[serde(default)]
    pub glide_pre: bool,
    #[serde(default)]
    pub glide_post: bool,
    #[serde(default)]
    pub glide_ms: i64,
}

impl Channel {
    fn glide_time(&self) -> i64 {
        if self.glide_ms == 0 {
            60
        } else {
            self.glide_ms
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Note {
    pub pitch: i64,
    pub volume: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Pattern {
    pub rows: Vec<Vec<Note>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Song {
    pub version: i64,
    #[serde(default)]
    pub title: String,
    pub bpm: i64,
    pub channels: Vec<Channel>,
    pub patterns: Vec<Pattern>,
    pub order: Vec<i64>,
    #[serde(default)]
    pub r#loop: bool,
}

pub fn parse(data: &[u8]) -> Result<Song, String> {
    if data.len() > 8 << 20 {
        return Err("vtune: the file is too big".into());
    }
    let s: Song = serde_json::from_slice(data).map_err(|e| format!("vtune: {e}"))?;
    if s.version != 1 {
        return Err(format!(
            "vtune: version {} is not supported (1 is)",
            s.version
        ));
    }
    if !(20..=400).contains(&s.bpm) {
        return Err(format!("vtune: bpm {} out of range 20..400", s.bpm));
    }
    if s.channels.is_empty() || s.channels.len() > 8 {
        return Err("vtune: 1..8 channels".into());
    }
    for (i, c) in s.channels.iter().enumerate() {
        if !["sine", "square", "triangle", "saw", "noise"].contains(&c.wave.as_str()) {
            return Err(format!("vtune: channel {i}: unknown wave {:?}", c.wave));
        }
    }
    for (i, p) in s.patterns.iter().enumerate() {
        if p.rows.is_empty() || p.rows.len() > 16384 {
            return Err(format!("vtune: pattern {i}: 1..16384 rows"));
        }
        if p.rows.iter().any(|r| r.len() != s.channels.len()) {
            return Err(format!(
                "vtune: pattern {i}: a row without a cell per channel"
            ));
        }
    }
    if s.order
        .iter()
        .any(|&o| o < 0 || o as usize >= s.patterns.len())
    {
        return Err("vtune: the order refers to a missing pattern".into());
    }
    Ok(s)
}

pub fn freq(pitch: i64) -> f64 {
    440.0 * 2f64.powf((pitch - 69) as f64 / 12.0)
}

pub fn row_start(row: usize, bpm: i64, sr: usize) -> usize {
    (row as i64 * sr as i64 * 15 / bpm) as usize
}

impl Song {
    fn rows(&self) -> Vec<&Vec<Note>> {
        self.order
            .iter()
            .flat_map(|&o| self.patterns[o as usize].rows.iter())
            .collect()
    }

    /// Seconds of one pass through the order.
    pub fn seconds(&self) -> f64 {
        let rows: usize = self
            .order
            .iter()
            .map(|&o| self.patterns[o as usize].rows.len())
            .sum();
        rows as f64 * 15.0 / self.bpm as f64
    }

    /// One pass of the song as mono samples in -1..1.
    pub fn render(&self, sr: usize) -> Result<Vec<f32>, String> {
        let rows = self.rows();
        let total = row_start(rows.len(), self.bpm, sr);
        if total > MAX_SECONDS * sr {
            return Err("vtune: the song is longer than 10 minutes".into());
        }
        let mut out = vec![0f32; total];
        if total == 0 {
            return Ok(out);
        }
        for (ch, c) in self.channels.iter().enumerate() {
            let plan = plan_channel(&rows, ch, c, self.bpm, sr, MASTER_GAIN);
            plan.render(&mut out);
        }
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        if peak > MASTER_GAIN {
            let k = MASTER_GAIN / peak;
            out.iter_mut().for_each(|v| *v *= k);
        }
        Ok(out)
    }
}

#[derive(Clone, Copy)]
struct Segment {
    start: usize,
    end: usize,
    pitch: i64,
    vol: i64,
}

fn segments(rows: &[&Vec<Note>], ch: usize) -> Vec<Segment> {
    let mut out: Vec<Segment> = vec![];
    let mut cur: Option<usize> = None;
    for (r, row) in rows.iter().enumerate() {
        let n = row[ch];
        if n.pitch >= 0 {
            if let Some(c) = cur.take() {
                out[c].end = r;
            }
            out.push(Segment {
                start: r,
                end: r,
                pitch: n.pitch,
                vol: n.volume,
            });
            cur = Some(out.len() - 1);
        } else if n.volume == 0
            && let Some(c) = cur.take()
        {
            out[c].end = r;
        }
    }
    if let Some(c) = cur {
        out[c].end = rows.len();
    }
    out
}

#[derive(Clone, Copy)]
struct Env {
    attack: usize,
    decay: usize,
    release: usize,
    sustain: f64,
    start: f64,
}

impl Env {
    fn new(e: Envelope, sr: usize) -> Env {
        let ms = |v: i64| (v.max(0) * sr as i64 / 1000) as usize;
        Env {
            attack: ms(e.attack).max((MIN_ATTACK_MS * sr as f64 / 1000.0) as usize),
            decay: ms(e.decay),
            release: ms(e.release).max((MIN_RELEASE_MS * sr as f64 / 1000.0) as usize),
            sustain: e.sustain.clamp(0, 100) as f64 / 100.0,
            start: 0.0,
        }
    }

    fn level(&self, i: usize) -> f64 {
        if i < self.attack {
            return self.start + (1.0 - self.start) * (i + 1) as f64 / self.attack as f64;
        }
        let j = i - self.attack;
        if j < self.decay {
            return 1.0 - (1.0 - self.sustain) * j as f64 / self.decay as f64;
        }
        self.sustain
    }

    fn at(&self, i: usize, held: usize) -> f64 {
        if i < held {
            return self.level(i);
        }
        if held == 0 {
            return 0.0;
        }
        let from = self.level(held - 1);
        from * (1.0 - (i - held) as f64 / self.release.max(1) as f64).max(0.0)
    }
}

#[derive(Clone, Copy)]
struct Glide {
    into: bool,
    w0: i64,
    w1: i64,
    from: f64,
    to: f64,
    ln: f64,
}

impl Glide {
    fn new(into: bool, w0: i64, w1: i64, from: f64, to: f64) -> Glide {
        Glide {
            into,
            w0,
            w1,
            from,
            to,
            ln: (to / from).ln(),
        }
    }
    fn at(&self, i: i64) -> f64 {
        if i <= self.w0 {
            return self.from;
        }
        if i >= self.w1 {
            return self.to;
        }
        let k = (i - self.w0) as f64 / (self.w1 - self.w0) as f64;
        let k = k * k * (3.0 - 2.0 * k);
        self.from * (k * self.ln).exp()
    }
}

#[derive(Clone)]
struct Voice {
    wave: u8,
    duty: i64,
    freq: f64,
    sr: usize,
    seed: u32,
    env: Env,
    phase0: f64,
    glides: Vec<Glide>,
}

fn wave_id(w: &str) -> u8 {
    match w {
        "sine" => 0,
        "square" => 1,
        "triangle" => 2,
        "saw" => 3,
        _ => 4,
    }
}

fn seed_for(ch: usize, row: usize) -> u32 {
    let mut x =
        ((ch as u32) + 1).wrapping_mul(0x9E37_79B1) ^ ((row as u32) + 1).wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    if x & 0x7FFF == 0 {
        x = 1;
    }
    x
}

impl Voice {
    fn freq_at(&self, i: i64) -> f64 {
        let mut f = self.freq;
        for g in &self.glides {
            if (g.into && i < g.w1) || (!g.into && i >= g.w0) {
                f = g.at(i);
            }
        }
        f
    }

    fn advance(&self, n: usize) -> f64 {
        let mut phase = self.phase0;
        if self.glides.is_empty() {
            phase += n as f64 * self.freq / self.sr as f64;
        } else {
            let mut i = 0;
            while i < n {
                let inc = self.freq_at(i as i64) / self.sr as f64;
                phase += (8.min(n - i)) as f64 * inc;
                i += 8;
            }
        }
        phase - phase.floor()
    }

    fn mix(&self, dst: &mut [f32], held: usize, amp: f32) {
        if amp == 0.0 || dst.is_empty() {
            return;
        }
        let duty = if self.duty == 0 {
            0.5
        } else {
            self.duty as f64 / 100.0
        };
        let mut inc = self.freq / self.sr as f64;
        let sliding = !self.glides.is_empty();
        let mut phase = self.phase0;
        let mut lfsr = self.seed;
        let mut noise = 1f32;
        for (i, d) in dst.iter_mut().enumerate() {
            if sliding && i & 7 == 0 {
                inc = self.freq_at(i as i64) / self.sr as f64;
            }
            let s: f32 = match self.wave {
                0 => (2.0 * std::f64::consts::PI * phase).sin() as f32,
                1 => {
                    let mut s = if phase < duty { 1.0 } else { -1.0 };
                    s += blep(phase, inc);
                    let mut x = phase + 1.0 - duty;
                    if x >= 1.0 {
                        x -= 1.0;
                    }
                    s -= blep(x, inc);
                    s as f32
                }
                2 => (4.0 * (phase - 0.5).abs() - 1.0) as f32,
                3 => (2.0 * phase - 1.0 - blep(phase, inc)) as f32,
                _ => noise,
            };
            *d += s * amp * self.env.at(i, held) as f32;
            phase += inc;
            if phase >= 1.0 {
                phase -= phase.floor();
                if self.wave == 4 {
                    let bit = (lfsr ^ (lfsr >> 1)) & 1;
                    lfsr = ((lfsr >> 1) | (bit << 14)) & 0x7FFF;
                    noise = if lfsr & 1 == 1 { 1.0 } else { -1.0 };
                }
            }
        }
    }
}

fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

struct Plan {
    voices: Vec<Voice>,
    join: Vec<bool>,
    starts: Vec<usize>,
    ends: Vec<usize>,
    amps: Vec<f32>,
}

fn plan_channel(
    rows: &[&Vec<Note>],
    ch: usize,
    c: &Channel,
    bpm: i64,
    sr: usize,
    gain: f32,
) -> Plan {
    let ch_vol = c.volume.clamp(0, 100) as f64 / 100.0;
    let segs = if ch_vol == 0.0 {
        vec![]
    } else {
        segments(rows, ch)
    };
    let env = Env::new(c.env.unwrap_or(DEFAULT_ENV), sr);
    let mut voices: Vec<Voice> = segs
        .iter()
        .map(|sg| Voice {
            wave: wave_id(&c.wave),
            duty: c.duty,
            freq: freq(sg.pitch),
            sr,
            seed: seed_for(ch, sg.start),
            env,
            phase0: 0.0,
            glides: vec![],
        })
        .collect();
    let mut join = vec![false; segs.len()];
    if c.glide_pre || c.glide_post {
        let ms = c.glide_time();
        for i in 0..segs.len().saturating_sub(1) {
            let (a, b) = (segs[i], segs[i + 1]);
            if a.end != b.start {
                continue;
            }
            let a0 = row_start(a.start, bpm, sr) as i64;
            let bs = row_start(b.start, bpm, sr) as i64;
            let e = row_start(b.end, bpm, sr) as i64;
            let glide_n = ms * sr as i64 / 1000;
            let pre = if c.glide_pre { glide_n.min(bs - a0) } else { 0 };
            let post = if c.glide_post { glide_n.min(e - bs) } else { 0 };
            if pre + post == 0 {
                continue;
            }
            join[i] = true;
            let (w0, w1) = (bs - pre, bs + post);
            let (fa, fb) = (voices[i].freq, voices[i + 1].freq);
            voices[i]
                .glides
                .push(Glide::new(false, w0 - a0, w1 - a0, fa, fb));
            voices[i + 1]
                .glides
                .push(Glide::new(true, w0 - bs, w1 - bs, fa, fb));
        }
    }
    for i in 0..segs.len().saturating_sub(1) {
        if !join[i] {
            continue;
        }
        let a = row_start(segs[i].start, bpm, sr);
        let b = row_start(segs[i].end, bpm, sr);
        let amp = gain * (ch_vol * segs[i].vol as f64 / 100.0) as f32;
        let phase = voices[i].advance(b - a);
        let level = if b > a {
            voices[i].env.level(b - a - 1)
        } else {
            0.0
        };
        let next_amp = gain * (ch_vol * segs[i + 1].vol as f64 / 100.0) as f32;
        let next = &mut voices[i + 1];
        next.phase0 = phase;
        if next_amp > 0.0 && b > a {
            next.env.start = (level * amp as f64 / next_amp as f64).min(4.0);
            let next_len = row_start(segs[i + 1].end, bpm, sr) - b;
            next.env.attack = next
                .env
                .attack
                .max(((c.glide_time() * sr as i64 / 1000) as usize).min(next_len));
        }
    }
    Plan {
        starts: segs.iter().map(|s| row_start(s.start, bpm, sr)).collect(),
        ends: segs.iter().map(|s| row_start(s.end, bpm, sr)).collect(),
        amps: segs
            .iter()
            .map(|s| gain * (ch_vol * s.vol as f64 / 100.0) as f32)
            .collect(),
        voices,
        join,
    }
}

impl Plan {
    fn render(&self, out: &mut [f32]) {
        for i in 0..self.voices.len() {
            let (a, b) = (self.starts[i], self.ends[i]);
            let mut end = out.len().min(b + self.voices[i].env.release);
            if self.join[i] {
                end = b;
            }
            if end <= a {
                continue;
            }
            self.voices[i].mix(&mut out[a..end], b - a, self.amps[i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = r#"{"version":1,"title":"t","bpm":120,
      "channels":[{"name":"a","wave":"square","volume":80,"duty":25},
                  {"name":"b","wave":"noise","volume":50,"env":{"a":5,"d":20,"s":50,"r":40},"glide_pre":true}],
      "patterns":[{"name":"A","rows":[[{"pitch":69,"volume":100},{"pitch":40,"volume":100}],
                                     [{"pitch":-1,"volume":100},{"pitch":-1,"volume":0}],
                                     [{"pitch":72,"volume":80},{"pitch":-1,"volume":0}],
                                     [{"pitch":-1,"volume":0},{"pitch":-1,"volume":0}]]}],
      "order":[0,0],"loop":true}"#;

    #[test]
    fn renders_a_song() {
        let s = parse(SONG.as_bytes()).unwrap();
        let sr = 22050;
        let pcm = s.render(sr).unwrap();
        assert_eq!(pcm.len(), row_start(8, 120, sr), "8 rows of 1/8 s");
        assert!((s.seconds() - 1.0).abs() < 1e-9);
        let peak = pcm.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.1 && peak <= 0.8 + 1e-6, "peak {peak}");
        // the last row of each pass is silent apart from the releases
        let last = &pcm[row_start(7, 120, sr) + sr / 14..row_start(8, 120, sr)];
        assert!(last.iter().all(|v| v.abs() < 1e-3));
    }

    #[test]
    fn the_glide_joins_notes() {
        let mut s = parse(SONG.as_bytes()).unwrap();
        s.channels[0].glide_post = true;
        assert!(s.render(8000).is_ok());
        assert!(parse(br#"{"version":2}"#).is_err());
        assert!((freq(69) - 440.0).abs() < 1e-9);
    }
}
