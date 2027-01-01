//! Figured wood, binding and polished hardware. The existing silhouette mesh
//! clips the grain. All textures belong to the current editor context.
use crate::art::Outline;
use egui::epaint::{Mesh, Vertex};
use egui::{Color32, Context, Pos2, Shape, Stroke, pos2, vec2};

fn tint(name: &str) -> [f32; 3] {
    match name {
        "wren" => [222., 125., 49.],
        "kestrel" => [42., 151., 156.],
        "noctule" => [90., 102., 158.],
        "tawny" => [202., 116., 65.],
        "vesper" => [147., 79., 131.],
        "rook" => [76., 110., 137.],
        "swift" => [69., 153., 122.],
        "linnet" => [193., 67., 52.],
        "serotine" => [156., 71., 46.],
        _ => [161., 108., 71.],
    }
}

// Approximate distance to the perimeter in millimetres. Two chamfer
// sweeps keep the bevel continuous around concave tips and cutaways.
fn relief(o: &Outline, w: usize, h: usize) -> Vec<f32> {
    let mut d = vec![1000_f32; w * h];
    let mut a = *o.points.last().unwrap();
    for &b in &o.points {
        let steps = ((b - a).length() * 2.).ceil().max(1.) as usize;
        for i in 0..steps {
            let p = (a + (b - a) * (i as f32 / steps as f32) - o.min) * 2.;
            d[p.y.round() as usize * w + p.x.round() as usize] = 0.;
        }
        a = b;
    }
    for _ in 0..2 {
        for y in 1..h {
            for x in 1..w - 1 {
                let i = y * w + x;
                d[i] = d[i]
                    .min(d[i - 1].min(d[i - w]) + 0.5)
                    .min(d[i - w - 1].min(d[i - w + 1]) + std::f32::consts::FRAC_1_SQRT_2);
            }
        }
        d.reverse();
    }
    d
}

fn grain(o: &Outline, name: &str) -> egui::ColorImage {
    let size = (o.max - o.min) * 2.;
    let (w, h) = (size.x.ceil() as usize + 1, size.y.ceil() as usize + 1);
    let distance = relief(o, w, h);
    let base = tint(name);
    let mut pixels = Vec::with_capacity(w * h);
    for (i, d) in distance.into_iter().enumerate() {
        let x = (i % w) as f32 * 0.5;
        let y = (i / w) as f32 * 0.5;
        let u = x * 2. / size.x;
        let v = y * 2. / size.y;
        let rings = y + 2.8 * (0.024 * x + 0.07 * y).sin() + 0.6 * (x * 0.05 - y * 0.08).sin();
        let pores =
            (rings * 2.7).sin() * 0.028 + (rings * 0.65).sin() * 0.034 + (rings * 5.1).cos() * 0.02;
        let figure = (x * 0.33 + (y * 0.08).sin() + 1.8 * (x * 0.13 + y * 0.018).sin()).cos();
        let shade = (0.32 + 0.68 * (1. - (-d / 21.).exp()))
            * (1.13 - v * 0.31 + pores + figure * 0.074 + 0.04 * (rings * 0.2).sin());
        let gloss = 46. * (-((u + 0.52 * v - 0.77) * 5.).powi(2)).exp()
            + 22. * (-((u + 0.52 * v - 0.98) * 13.).powi(2)).exp();
        let edge = 72. * (-((d - 4.5) * 0.52).powi(2)).exp();
        let c = base.map(|val| (val * shade + gloss + edge) as u8);
        pixels.push(if (1.0..2.0).contains(&d) {
            Color32::from_rgb(232, 193, 128)
        } else {
            Color32::from_rgb(c[0], c[1], c[2])
        });
    }
    egui::ColorImage::new([w, h], pixels)
}

pub fn paint(ctx: &Context, sh: &mut Vec<Shape>, o: &Outline, at: Pos2, scale: f32, name: &str) {
    let key = egui::Id::unique(("finish", name, o.neck_join_mm.is_some()));
    let cached = ctx.data(|d| d.get_temp::<egui::TextureHandle>(key));
    let tex = cached.unwrap_or_else(|| {
        let t = ctx.load_texture(name, grain(o, name), egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(key, t.clone()));
        t
    });
    let vertices = o
        .points
        .iter()
        .map(|&p| {
            let uv = (p - o.min) / (o.max - o.min);
            Vertex { pos: at + p * scale, uv: pos2(uv.x, uv.y), color: Color32::WHITE }
        })
        .collect();
    let pts: Vec<_> = o.points.iter().map(|p| at + *p * scale).collect();
    sh.push(Shape::closed_line(
        pts.iter().map(|p| *p + vec2(0., 2.)).collect(),
        Stroke::new(4., Color32::from_black_alpha(120)),
    ));
    sh.push(Shape::mesh(Mesh { vertices, indices: o.triangles.clone(), texture_id: tex.id() }));
    sh.push(Shape::closed_line(pts, Stroke::new(1., Color32::from_rgb(184, 143, 91))));
}

pub fn span(o: &Outline, x: f32) -> Option<(f32, f32)> {
    let mut ys = Vec::new();
    let mut a = *o.points.last()?;
    for &b in &o.points {
        if (a.x < x) != (b.x < x) {
            ys.push(a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x));
        }
        a = b;
    }
    ys.sort_by(f32::total_cmp);
    ys.as_chunks::<2>()
        .0
        .iter()
        .map(|p| (p[0], p[1]))
        .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
}

pub fn post(sh: &mut Vec<Shape>, at: Pos2, r: f32) {
    for (scale, dy, color) in [
        (1.2, 0.12, Color32::BLACK),
        (1., 0., Color32::LIGHT_GRAY),
        (0.86, 0.1, Color32::from_gray(65)),
        (0.58, 0., Color32::from_gray(176)),
        (0.32, -0.16, Color32::WHITE),
    ] {
        sh.push(Shape::circle_filled(at + vec2(0., r * dy), r * scale, color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art;
    #[test]
    fn every_finish_has_a_bound_edge_and_a_lit_interior() {
        for name in art::BODIES {
            for outline in [art::body(name), art::headstock(name)].into_iter().flatten() {
                let img = grain(outline, name);
                assert!(img.pixels.iter().any(|c| c.r() > 200));
                assert!(img.pixels.iter().any(|c| c.r() < 100));
            }
        }
    }
}
