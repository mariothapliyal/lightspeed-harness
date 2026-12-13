//! Line drawings in SVG: top, front, right and isometric views.
//! For looking at only; a drawing proves nothing about the geometry.

use std::fmt::Write;

use crate::vector::{dot, Vec3};

const CELL: f64 = 400.0;
const MARGIN: f64 = 20.0;

pub fn svg(lines: &[Vec<Vec3>], title: &str) -> Vec<u8> {
    let s = 1.0 / 2f64.sqrt();
    let t = 1.0 / 6f64.sqrt();
    let views: [(&str, Vec3, Vec3); 4] = [
        ("Top (X right, Y up)", [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ("Front (X right, Z up)", [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ("Right (Y right, Z up)", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ("Isometric", [-s, s, 0.0], [-t, -t, 2.0 * t]),
    ];
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n<title>{title}</title>\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n",
        w = 2.0 * CELL,
        h = 2.0 * CELL,
        title = escape(title)
    );
    for (index, (name, right, up)) in views.iter().enumerate() {
        let x0 = (index % 2) as f64 * CELL;
        let y0 = (index / 2) as f64 * CELL;
        let projected: Vec<Vec<(f64, f64)>> = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|p| (dot(*p, *right), dot(*p, *up)))
                    .collect()
            })
            .collect();
        let points = projected.iter().flatten();
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for &(x, y) in points {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let span = (max_x - min_x).max(max_y - min_y).max(1e-9);
        let fit = (CELL - 2.0 * MARGIN - 20.0) / span;
        let cx = x0 + CELL / 2.0 - fit * (min_x + max_x) / 2.0;
        let cy = y0 + CELL / 2.0 + 10.0 + fit * (min_y + max_y) / 2.0;
        let _ = writeln!(
            out,
            "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"14\">{}</text>",
            x0 + MARGIN,
            y0 + MARGIN,
            name
        );
        for line in &projected {
            if line.len() < 2 || !min_x.is_finite() {
                continue;
            }
            let path: Vec<String> = line
                .iter()
                .map(|(x, y)| format!("{:.3},{:.3}", cx + fit * x, cy - fit * y))
                .collect();
            let _ = writeln!(
                out,
                "<polyline points=\"{}\" fill=\"none\" stroke=\"black\" stroke-width=\"1\"/>",
                path.join(" ")
            );
        }
    }
    out.push_str("</svg>\n");
    out.into_bytes()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::vector::cross;

    #[test]
    fn isometric_camera_views_from_positive_octant() {
        let s = 1.0 / 2f64.sqrt();
        let t = 1.0 / 6f64.sqrt();
        let right = [-s, s, 0.0];
        let up = [-t, -t, 2.0 * t];
        let towards_camera = cross(right, up);
        assert!(
            towards_camera.iter().all(|&c| c > 0.5),
            "{towards_camera:?}"
        );
        // Verify rendered isometric polyline places +X to the left of origin and +Y to the right.
        let drawn =
            String::from_utf8(svg(&[vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]], "x-axis")).unwrap();
        let iso_section = drawn.split("Isometric").nth(1).unwrap();
        let points_attr = iso_section
            .split("points=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let coords: Vec<(f64, f64)> = points_attr
            .split_whitespace()
            .map(|pair| {
                let (x, y) = pair.split_once(',').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect();
        // +X projects lower-left (smaller SVG x, larger SVG y) than origin.
        assert!(coords[1].0 < coords[0].0, "{coords:?}");
        assert!(coords[1].1 > coords[0].1, "{coords:?}");
    }
}
