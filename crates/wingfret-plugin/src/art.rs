//! Body and headstock outlines: vector assets in millimetres, redrawn from the concept art
//! (architecture section 15.2).
//!
//! Each asset is an SVG file with one closed path (`id="outline"`) using absolute `M`, `L`, `C`
//! and `Z` commands. The instrument lies as in the plugin window: neck to the left, bass side down.
//! Bodies have their origin at the bridge on the centre line and carry the neck joint
//! (`data-neck-join-mm`); headstocks have their origin at the nut.
//!
//! Outlines are parsed and triangulated once, on the GUI thread, the first time they are drawn.

use egui::{Vec2, vec2};
use std::sync::OnceLock;

/// Body names an instrument file may use.
pub const BODIES: [&str; 9] =
    ["wren", "kestrel", "noctule", "tawny", "vesper", "rook", "swift", "linnet", "serotine"];
/// Headstock names (Noctule and Vesper are headless).
pub const HEADSTOCKS: [&str; 7] =
    ["wren", "kestrel", "tawny", "rook", "swift", "linnet", "serotine"];

const BODY_SVG: [&str; BODIES.len()] = [
    include_str!("../assets/bodies/wren.svg"),
    include_str!("../assets/bodies/kestrel.svg"),
    include_str!("../assets/bodies/noctule.svg"),
    include_str!("../assets/bodies/tawny.svg"),
    include_str!("../assets/bodies/vesper.svg"),
    include_str!("../assets/bodies/rook.svg"),
    include_str!("../assets/bodies/swift.svg"),
    include_str!("../assets/bodies/linnet.svg"),
    include_str!("../assets/bodies/serotine.svg"),
];
const HEADSTOCK_SVG: [&str; HEADSTOCKS.len()] = [
    include_str!("../assets/headstocks/wren.svg"),
    include_str!("../assets/headstocks/kestrel.svg"),
    include_str!("../assets/headstocks/tawny.svg"),
    include_str!("../assets/headstocks/rook.svg"),
    include_str!("../assets/headstocks/swift.svg"),
    include_str!("../assets/headstocks/linnet.svg"),
    include_str!("../assets/headstocks/serotine.svg"),
];

/// A closed outline in millimetres with its triangulation.
#[derive(Debug, Clone)]
pub struct Outline {
    pub points: Vec<Vec2>,
    /// Triangles as indices into `points`.
    pub triangles: Vec<u32>,
    pub min: Vec2,
    pub max: Vec2,
    /// Body only: the neck joint, millimetres from the bridge (negative: toward the neck).
    pub neck_join_mm: Option<f32>,
}

pub fn body(name: &str) -> Option<&'static Outline> {
    static CACHE: [OnceLock<Option<Outline>>; BODIES.len()] =
        [const { OnceLock::new() }; BODIES.len()];
    let i = BODIES.iter().position(|n| *n == name)?;
    CACHE[i].get_or_init(|| Outline::from_svg(BODY_SVG[i])).as_ref()
}

pub fn headstock(name: &str) -> Option<&'static Outline> {
    static CACHE: [OnceLock<Option<Outline>>; HEADSTOCKS.len()] =
        [const { OnceLock::new() }; HEADSTOCKS.len()];
    let i = HEADSTOCKS.iter().position(|n| *n == name)?;
    CACHE[i].get_or_init(|| Outline::from_svg(HEADSTOCK_SVG[i])).as_ref()
}

impl Outline {
    pub fn from_svg(svg: &str) -> Option<Self> {
        let path = attr(svg.get(svg.find("id=\"outline\"")?..)?, "d")?;
        let neck_join_mm = attr(svg, "data-neck-join-mm").and_then(|v| v.parse().ok());
        let mut points = flatten(path)?;
        if points.len() < 3 {
            return None;
        }
        if signed_area(&points) < 0.0 {
            points.reverse();
        }
        let triangles = triangulate(&points);
        let min = points.iter().fold(vec2(f32::MAX, f32::MAX), |m, p| m.min(*p));
        let max = points.iter().fold(vec2(f32::MIN, f32::MIN), |m, p| m.max(*p));
        Some(Self { points, triangles, min, max, neck_join_mm })
    }

    pub fn area(&self) -> f32 {
        signed_area(&self.points).abs()
    }
}

/// Value of `name="..."` in `text`.
fn attr<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = text.find(&key)? + key.len();
    let len = text[start..].find('"')?;
    Some(&text[start..start + len])
}

/// Points of a path with absolute M, L, C and Z commands; curves are cut into segments about
/// 3 mm long.
fn flatten(d: &str) -> Option<Vec<Vec2>> {
    let mut out: Vec<Vec2> = Vec::new();
    let mut cmd = ' ';
    let mut nums: Vec<f32> = Vec::new();
    let mut cur = Vec2::ZERO;
    let emit = |cmd: char, nums: &[f32], cur: &mut Vec2, out: &mut Vec<Vec2>| -> Option<()> {
        match cmd {
            'M' | 'L' => {
                for p in nums.as_chunks::<2>().0 {
                    *cur = vec2(p[0], p[1]);
                    out.push(*cur);
                }
            }
            'C' => {
                for c in nums.as_chunks::<6>().0 {
                    let (p0, p1, p2, p3) =
                        (*cur, vec2(c[0], c[1]), vec2(c[2], c[3]), vec2(c[4], c[5]));
                    let len = (p1 - p0).length() + (p2 - p1).length() + (p3 - p2).length();
                    let steps = (len / 3.0).ceil().clamp(1.0, 16.0) as usize;
                    for k in 1..=steps {
                        let t = k as f32 / steps as f32;
                        let u = 1.0 - t;
                        out.push(
                            p0 * (u * u * u)
                                + p1 * (3.0 * u * u * t)
                                + p2 * (3.0 * u * t * t)
                                + p3 * (t * t * t),
                        );
                    }
                    *cur = p3;
                }
            }
            'Z' | ' ' => {}
            _ => return None,
        }
        Some(())
    };
    let mut token = String::new();
    let flush = |token: &mut String, nums: &mut Vec<f32>| -> Option<()> {
        if !token.is_empty() {
            nums.push(token.parse().ok()?);
            token.clear();
        }
        Some(())
    };
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() && ch != 'e' && ch != 'E' {
            flush(&mut token, &mut nums)?;
            emit(cmd, &nums, &mut cur, &mut out)?;
            nums.clear();
            cmd = ch;
        } else if ch == ' ' || ch == ',' || ch == '\n' || ch == '\t' {
            flush(&mut token, &mut nums)?;
        } else if ch == '-' && !token.is_empty() && !token.ends_with(['e', 'E']) {
            flush(&mut token, &mut nums)?;
            token.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut nums)?;
    emit(cmd, &nums, &mut cur, &mut out)?;
    // Drop repeated points (the closing point repeats the first).
    out.dedup_by(|a, b| (*a - *b).length() < 1e-3);
    while out.len() > 1 && (out[0] - out[out.len() - 1]).length() < 1e-3 {
        out.pop();
    }
    Some(out)
}

/// Positive for counter-clockwise points in a y-up frame (clockwise on screen).
fn signed_area(p: &[Vec2]) -> f32 {
    let n = p.len();
    0.5 * (0..n).map(|i| p[i].x * p[(i + 1) % n].y - p[(i + 1) % n].x * p[i].y).sum::<f32>()
}

fn cross(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn inside(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    cross(a, b, p) > 0.0 && cross(b, c, p) > 0.0 && cross(c, a, p) > 0.0
}

/// Ear clipping for a simple polygon with positive signed area.
fn triangulate(p: &[Vec2]) -> Vec<u32> {
    let mut idx: Vec<usize> = (0..p.len()).collect();
    let mut tris = Vec::with_capacity(3 * p.len());
    let mut guard = 0;
    while idx.len() > 3 && guard < 4 * p.len() * p.len() {
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            guard += 1;
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (p[ia], p[ib], p[ic]);
            if cross(a, b, c) <= 0.0 {
                continue; // reflex or flat
            }
            let blocked =
                idx.iter().any(|&j| j != ia && j != ib && j != ic && inside(p[j], a, b, c));
            if blocked {
                continue;
            }
            tris.extend([ia as u32, ib as u32, ic as u32]);
            idx.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            // Degenerate input (touching edges): clip the flattest corner to make progress.
            let k = (0..m)
                .max_by(|&x, &y| {
                    let f =
                        |k: usize| cross(p[idx[(k + m - 1) % m]], p[idx[k]], p[idx[(k + 1) % m]]);
                    f(x).total_cmp(&f(y))
                })
                .unwrap_or(0);
            tris.extend([idx[(k + m - 1) % m] as u32, idx[k] as u32, idx[(k + 1) % m] as u32]);
            idx.remove(k);
        }
    }
    if idx.len() == 3 {
        tris.extend(idx.iter().map(|&i| i as u32));
    }
    tris
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = (&'static str, &'static Outline)> {
        BODIES
            .iter()
            .map(|n| (*n, body(n).unwrap_or_else(|| panic!("body {n} does not parse"))))
            .chain(HEADSTOCKS.iter().map(|n| {
                (*n, headstock(n).unwrap_or_else(|| panic!("headstock {n} does not parse")))
            }))
    }

    /// The triangles cover the outline exactly once: their areas add up to its area.
    #[test]
    fn outlines_parse_and_triangulate() {
        for (name, o) in all() {
            assert!(o.points.len() > 30, "{name}: {} points", o.points.len());
            let tri: f32 = o
                .triangles
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let [a, b, c] = [0, 1, 2].map(|i| o.points[t[i] as usize]);
                    0.5 * cross(a, b, c).abs()
                })
                .sum();
            let area = o.area();
            assert!(
                (tri / area - 1.0).abs() < 0.005,
                "{name}: triangles {tri:.0} mm² vs outline {area:.0} mm²"
            );
            assert_eq!(o.triangles.len(), 3 * (o.points.len() - 2), "{name}");
        }
    }

    /// Bodies are drawn to scale: sizes of real instruments, the bridge inside the body and the
    /// neck joint ahead of it.
    #[test]
    fn bodies_are_life_size_and_anchored() {
        for name in BODIES {
            let o = body(name).unwrap();
            let size = o.max - o.min;
            assert!((380.0..650.0).contains(&size.x), "{name}: {} mm long", size.x);
            assert!((250.0..450.0).contains(&size.y), "{name}: {} mm wide", size.y);
            assert!(o.min.x < -150.0 && o.max.x > 20.0, "{name}: bridge outside the body");
            // Check the two ends of the bridge on the mesh itself. A swept wing
            // can have much less wood on the bass side than on the treble side.
            for y_mm in [-30.0, 30.0] {
                let covered = o.triangles.as_chunks::<3>().0.iter().any(|tri| {
                    let [a, b, c] = tri.map(|i| o.points[i as usize]);
                    inside(vec2(0.0, y_mm), a, b, c)
                });
                assert!(covered, "{name}: bridge outside the wing at y = {y_mm} mm");
            }
            let j = o.neck_join_mm.expect("neck joint");
            assert!(j > o.min.x && j < -150.0, "{name}: neck joint at {j} mm");
        }
        for name in HEADSTOCKS {
            let o = headstock(name).unwrap();
            assert!(o.max.x <= 1.0 && o.min.x < -100.0, "{name}: headstock not left of the nut");
        }
    }

    #[test]
    fn instrument_files_name_existing_assets() {
        for text in [
            crate::WREN_TOML,
            crate::KESTREL_TOML,
            crate::NOCTULE_TOML,
            crate::SWIFT_TOML,
            crate::ROOK_TOML,
            crate::LINNET_TOML,
            crate::TAWNY_TOML,
            crate::VESPER_TOML,
            crate::SEROTINE_TOML,
        ] {
            let def = wingfret_instrument::parse(text).unwrap().def;
            assert_eq!(def.body, def.name.to_lowercase());
            assert!(body(&def.body).is_some(), "body {}", def.body);
            if let Some(h) = &def.headstock {
                assert_eq!(h, &def.body);
                assert!(headstock(h).is_some(), "headstock {h}");
            }
        }
    }

    #[test]
    fn path_parser_reads_compact_numbers() {
        let o = flatten("M0 0 L10-5 L10,5e0Z").unwrap();
        assert_eq!(o, vec![vec2(0.0, 0.0), vec2(10.0, -5.0), vec2(10.0, 5.0)]);
    }
}
