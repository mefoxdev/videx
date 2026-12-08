//! Reading `.vimg`, the pixel-art format of Vimg (vide-formats/vimg, version
//! 2): JSON with an indexed palette, frames of layers (zlib + base64 palette
//! indices) and animations. Flattening composites the visible layers like
//! Vimg does (source-over in sRGB, straight alpha).

use base64::Engine;
use serde_json::Value;
use std::io::Read;

pub const MAX_SIDE: usize = 4096;
pub const MAX_PIXELS: usize = 1 << 20;
const MAX_DATA: usize = 8 << 20;
const MAX_FILE: usize = 64 << 20;

pub struct Layer {
    pub visible: bool,
    pub opacity: u8,
    pub pix: Vec<u8>,
}

pub struct Frame {
    pub layers: Vec<Layer>,
}

pub struct Anim {
    pub name: String,
    pub ms: u32,
    pub frames: Vec<usize>,
}

pub struct Doc {
    pub w: usize,
    pub h: usize,
    pub palette: Vec<[u8; 4]>,
    pub frames: Vec<Frame>,
    pub anims: Vec<Anim>,
}

pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let h = s.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.is_ascii() {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?, if h.len() == 8 { b(6)? } else { 255 }])
}

pub fn parse(data: &[u8]) -> Result<Doc, String> {
    if data.len() > MAX_FILE {
        return Err("vimg: the file is too big".into());
    }
    let v: Value = serde_json::from_slice(data).map_err(|e| format!("vimg: not JSON: {e}"))?;
    match v["version"].as_u64() {
        Some(2) => {}
        Some(n) => return Err(format!("vimg: version {n} is not supported (2 is)")),
        None => return Err("vimg: no version".into()),
    }
    let w = v["width"].as_u64().unwrap_or(0) as usize;
    let h = v["height"].as_u64().unwrap_or(0) as usize;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
        return Err(format!("vimg: size {w}x{h} out of limits"));
    }
    let palette: Vec<[u8; 4]> = v["palette"]
        .as_array()
        .ok_or("vimg: no palette")?
        .iter()
        .map(|c| {
            c.as_str()
                .and_then(parse_color)
                .ok_or("vimg: bad palette color")
        })
        .collect::<Result<_, _>>()?;
    if palette.is_empty() || palette.len() > 256 {
        return Err("vimg: the palette must have 1..256 colors".into());
    }
    let n = w * h;
    let jframes = v["frames"].as_array().ok_or("vimg: no frames")?;
    if jframes.is_empty() || jframes.len() > 256 {
        return Err("vimg: 1..256 frames".into());
    }
    let layers: usize = jframes
        .iter()
        .map(|f| f["layers"].as_array().map(|l| l.len()).unwrap_or(0))
        .sum();
    if layers * n > MAX_DATA {
        return Err("vimg: too much pixel data".into());
    }
    let mut frames = vec![];
    for f in jframes {
        let mut out = Frame { layers: vec![] };
        for l in f["layers"]
            .as_array()
            .ok_or("vimg: a frame without layers")?
        {
            let pix = pixels(l["pixels"].as_str().unwrap_or(""), n)?;
            if pix.iter().any(|&i| i as usize >= palette.len()) {
                return Err("vimg: a pixel refers to a missing palette color".into());
            }
            out.layers.push(Layer {
                visible: l["visible"].as_bool().unwrap_or(true),
                opacity: l["opacity"].as_u64().unwrap_or(255).min(255) as u8,
                pix,
            });
        }
        if out.layers.is_empty() {
            return Err("vimg: a frame without layers".into());
        }
        frames.push(out);
    }
    let anims = v["animations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| Anim {
            name: a["name"].as_str().unwrap_or("").to_string(),
            ms: a["frame_duration_ms"]
                .as_u64()
                .unwrap_or(100)
                .clamp(1, 60000) as u32,
            frames: a["frames"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_u64())
                .map(|x| x as usize)
                .filter(|&x| x < frames.len())
                .take(4096)
                .collect(),
        })
        .filter(|a| !a.frames.is_empty())
        .collect();
    Ok(Doc {
        w,
        h,
        palette,
        frames,
        anims,
    })
}

/// One layer's indices: base64 of a zlib stream of exactly `want` bytes.
fn pixels(s: &str, want: usize) -> Result<Vec<u8>, String> {
    if s.len() / 4 * 3 > want + want / 2 + 1024 {
        return Err("vimg: pixel data too large".into());
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|e| format!("vimg: bad base64: {e}"))?;
    let mut z = flate2::read::ZlibDecoder::new(&raw[..]).take(want as u64 + 1);
    let mut out = Vec::with_capacity(want);
    z.read_to_end(&mut out)
        .map_err(|e| format!("vimg: bad zlib data: {e}"))?;
    if out.len() != want {
        return Err("vimg: pixel data of the wrong length".into());
    }
    Ok(out)
}

impl Doc {
    /// The visible layers of a frame, composited: RGBA, straight alpha.
    pub fn flatten(&self, frame: usize) -> Vec<u8> {
        let n = self.w * self.h;
        let mut out = vec![0u8; n * 4];
        let Some(f) = self.frames.get(frame) else {
            return out;
        };
        let mut acc = vec![[0f32; 4]; n];
        for l in &f.layers {
            if !l.visible || l.opacity == 0 {
                continue;
            }
            let op = l.opacity as f32 / 255.0;
            for (i, &idx) in l.pix.iter().enumerate() {
                let c = self.palette[idx as usize];
                let sa = c[3] as f32 / 255.0 * op;
                if sa == 0.0 {
                    continue;
                }
                let d = &mut acc[i];
                for k in 0..3 {
                    d[k] = c[k] as f32 * sa + d[k] * (1.0 - sa);
                }
                d[3] = sa + d[3] * (1.0 - sa);
            }
        }
        for (i, a) in acc.iter().enumerate() {
            let alpha = (a[3] * 255.0).round().min(255.0) as u8;
            if alpha == 0 {
                continue;
            }
            for k in 0..3 {
                out[i * 4 + k] = (a[k] / a[3]).round().min(255.0) as u8;
            }
            out[i * 4 + 3] = alpha;
        }
        out
    }
}

#[cfg(test)]
pub fn tests_sample() -> Vec<u8> {
    tests::sample()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    pub fn sample() -> Vec<u8> {
        // 2x1: a red pixel over a half-transparent blue one
        let enc = |px: &[u8]| {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(px).unwrap();
            base64::engine::general_purpose::STANDARD.encode(z.finish().unwrap())
        };
        serde_json::json!({
            "version": 2, "width": 2, "height": 1,
            "palette": ["#00000000", "#ff0000", "#0000ff80"],
            "frames": [
                {"name": "a", "layers": [
                    {"name": "bg", "visible": true, "opacity": 255, "pixels": enc(&[2, 2])},
                    {"name": "fg", "visible": true, "opacity": 255, "pixels": enc(&[1, 0])}]},
                {"name": "b", "layers": [
                    {"name": "bg", "visible": true, "opacity": 255, "pixels": enc(&[0, 1])}]}
            ],
            "animations": [{"name": "blink", "frame_duration_ms": 120, "frames": [0, 1, 9]}]
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn reads_and_flattens() {
        let d = parse(&sample()).unwrap();
        assert_eq!((d.w, d.h, d.frames.len()), (2, 1, 2));
        let px = d.flatten(0);
        assert_eq!(&px[0..4], &[255, 0, 0, 255], "red on top");
        assert_eq!(&px[4..8], &[0, 0, 255, 128], "the blue below shows");
        assert_eq!(d.anims[0].frames, [0, 1], "a missing frame is dropped");
        assert_eq!(d.anims[0].ms, 120);
    }

    #[test]
    fn refuses_bad_files() {
        assert!(parse(b"{}").is_err());
        assert!(parse(br#"{"version":3}"#).is_err());
        let mut v: Value = serde_json::from_slice(&sample()).unwrap();
        v["frames"][0]["layers"][0]["pixels"] = "AAAA".into();
        assert!(parse(v.to_string().as_bytes()).is_err());
    }
}
