//! Renders the fretboard view to an image without a window (for PR screenshots and design
//! checks). egui's triangles are rasterised on the CPU and written as a PPM file.
//!
//! `cargo run -p wingfret-plugin --example fretboard_preview -- out.ppm [scale] [instrument.toml]
//! [--left]`

use egui::epaint::{ClippedPrimitive, Primitive};
use egui::{ColorImage, ImageData, TextureId};
use std::collections::HashMap;
use wingfret_instrument::MAX_STRINGS;
use wingfret_perform::{Articulation, FingeringView};
use wingfret_plugin::WingfretParams;
use wingfret_plugin::editor::{BASS_WINDOW_W, WINDOW_W, draw_fretboard};
use wingfret_plugin::shared::Shared;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).cloned().unwrap_or_else(|| "fretboard.ppm".into());
    let scale: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2.0);

    let inst = match args.get(3).filter(|a| !a.starts_with("--")) {
        Some(path) => {
            let text = std::fs::read_to_string(path).expect("read instrument");
            wingfret_instrument::parse(&text).expect("parse instrument").def
        }
        None => wingfret_plugin::builtin_instrument(),
    };
    let bass = inst.strings.iter().map(|s| s.note).fold(f32::MAX, f32::min) < 30.0
        && inst.strings.len() <= 5;
    let params = WingfretParams::default();
    let left_handed = args.iter().any(|a| a == "--left");
    // A held C major chord with the hand locked at fret 1 and light palm mute.
    let shared = Shared::default();
    let mut v = FingeringView {
        frets: [None; MAX_STRINGS],
        held: [false; MAX_STRINGS],
        hand: 1.0,
        hand_lock: Some(1.0),
        articulation: Articulation::Normal,
        palm: 0.3,
    };
    for (s, f) in [(0, 0.0), (1, 1.0), (2, 0.0), (3, 2.0), (4, 3.0)] {
        v.frets[s] = Some(f);
        v.held[s] = f > 0.0;
    }
    shared.publish(&v, 0, 0);
    let snap = shared.snapshot();

    let (w, h) = (if bass { BASS_WINDOW_W } else { WINDOW_W }, 470.0);
    let ctx = egui::Context::default();
    ctx.set_fonts(wingfret_plugin::editor::fonts());
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
        ..Default::default()
    };
    ctx.set_pixels_per_point(scale);
    let mut textures: HashMap<TextureId, ColorImage> = HashMap::new();
    let mut prims = Vec::new();
    // Two frames: the first builds the font atlas.
    for _ in 0..2 {
        let mut full = ctx.run_ui(input(), |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(0x1b, 0x20, 0x29))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    draw_fretboard(ui, &inst, &params, &snap, left_handed);
                });
        });
        for (id, deltas) in &full.textures_delta.set {
            for delta in deltas.iter() {
                let ImageData::Color(img) = &delta.image;
                match delta.pos {
                    None => {
                        textures.insert(*id, ColorImage::clone(img));
                    }
                    Some([x0, y0]) => {
                        let t = textures.get_mut(id).expect("patch of unknown texture");
                        for y in 0..img.size[1] {
                            for x in 0..img.size[0] {
                                t.pixels[(y0 + y) * t.size[0] + x0 + x] =
                                    img.pixels[y * img.size[0] + x];
                            }
                        }
                    }
                }
            }
        }
        full.textures_delta.clear();
        prims = ctx.tessellate(full.shapes, full.pixels_per_point);
    }

    let (pw, ph) = ((w * scale) as usize, (h * scale) as usize);
    let mut px = vec![[0.0f32; 4]; pw * ph];
    for ClippedPrimitive { clip_rect, primitive } in &prims {
        let Primitive::Mesh(mesh) = primitive else { continue };
        let tex = textures.get(&mesh.texture_id);
        let clip = [
            (clip_rect.min.x * scale).max(0.0) as i32,
            (clip_rect.min.y * scale).max(0.0) as i32,
            ((clip_rect.max.x * scale) as i32).min(pw as i32),
            ((clip_rect.max.y * scale) as i32).min(ph as i32),
        ];
        for tri in mesh.indices.chunks(3) {
            let v = [
                &mesh.vertices[tri[0] as usize],
                &mesh.vertices[tri[1] as usize],
                &mesh.vertices[tri[2] as usize],
            ];
            let p = v.map(|v| (v.pos.x * scale, v.pos.y * scale));
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = (p.iter().map(|q| q.0).fold(f32::MAX, f32::min).floor() as i32).max(clip[0]);
            let x1 = (p.iter().map(|q| q.0).fold(f32::MIN, f32::max).ceil() as i32).min(clip[2]);
            let y0 = (p.iter().map(|q| q.1).fold(f32::MAX, f32::min).floor() as i32).max(clip[1]);
            let y1 = (p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil() as i32).min(clip[3]);
            for y in y0..y1 {
                for x in x0..x1 {
                    let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((p[1].0 - cx) * (p[2].1 - cy) - (p[2].0 - cx) * (p[1].1 - cy)) / area;
                    let w1 = ((p[2].0 - cx) * (p[0].1 - cy) - (p[0].0 - cx) * (p[2].1 - cy)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let mut c = [0.0f32; 4];
                    for (k, vk) in v.iter().enumerate() {
                        let wk = [w0, w1, w2][k];
                        let col = vk.color.to_array();
                        for i in 0..4 {
                            c[i] += wk * col[i] as f32 / 255.0;
                        }
                    }
                    if let Some(t) = tex {
                        let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                        let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                        let tx = ((u * t.size[0] as f32) as usize).min(t.size[0] - 1);
                        let ty = ((vv * t.size[1] as f32) as usize).min(t.size[1] - 1);
                        let tc = t.pixels[ty * t.size[0] + tx].to_array();
                        for i in 0..4 {
                            c[i] *= tc[i] as f32 / 255.0;
                        }
                    }
                    // Premultiplied "over".
                    let d = &mut px[y as usize * pw + x as usize];
                    for i in 0..4 {
                        d[i] = c[i] + d[i] * (1.0 - c[3]);
                    }
                }
            }
        }
    }
    let mut bytes = format!("P6\n{pw} {ph}\n255\n").into_bytes();
    for p in &px {
        for &c in &p[..3] {
            // egui colours are in gamma space already.
            bytes.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    std::fs::write(&out, bytes).expect("write image");
    eprintln!("wrote {out} ({pw}x{ph})");
}
