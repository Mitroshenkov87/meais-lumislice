//! Mesh -> per-layer contours -> rasterized layer images.
//! Geometry uses standard plane-triangle intersection and even-odd scanline fill.

use lumislice_core::LayerImage;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

pub mod gpu;
pub mod stl;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SlicerBackend {
    #[default]
    Auto,
    Cpu,
    Gpu,
}

impl fmt::Display for SlicerBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        })
    }
}

impl FromStr for SlicerBackend {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "cpu" => Ok(Self::Cpu),
            "gpu" => Ok(Self::Gpu),
            _ => Err(format!(
                "unknown slicer backend {value:?}; expected auto, cpu, or gpu"
            )),
        }
    }
}

pub type Vec3 = [f32; 3];
pub type Tri = [Vec3; 3];

#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub tris: Vec<Tri>,
}

impl Mesh {
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for t in &self.tris {
            for v in t {
                for a in 0..3 {
                    lo[a] = lo[a].min(v[a]);
                    hi[a] = hi[a].max(v[a]);
                }
            }
        }
        (lo, hi)
    }
}

/// A 2D line segment produced by slicing a triangle with a Z plane.
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: [f32; 2],
    pub b: [f32; 2],
}

/// Intersect every triangle with plane z = `z`, returning cut segments.
pub fn slice_at_z(mesh: &Mesh, z: f32) -> Vec<Seg> {
    if !z.is_finite() {
        return Vec::new();
    }
    let mut segs = Vec::new();
    for t in &mesh.tris {
        let mut pts: Vec<[f32; 2]> = Vec::with_capacity(2);
        for e in 0..3 {
            let p = t[e];
            let q = t[(e + 1) % 3];
            if !p.iter().all(|c| c.is_finite()) || !q.iter().all(|c| c.is_finite()) {
                continue;
            }
            let (zp, zq) = (p[2], q[2]);
            // Edge crosses the plane (half-open to avoid double counting vertices).
            if (zp <= z && zq > z) || (zq <= z && zp > z) {
                let d = zq - zp;
                if !d.is_finite() || d.abs() < f32::EPSILON {
                    continue;
                }
                let tt = ((z - zp) / d).clamp(0.0, 1.0);
                let x = p[0] + (q[0] - p[0]) * tt;
                let y = p[1] + (q[1] - p[1]) * tt;
                if x.is_finite() && y.is_finite() {
                    pts.push([x, y]);
                }
            }
        }
        if pts.len() == 2 {
            segs.push(Seg {
                a: pts[0],
                b: pts[1],
            });
        }
    }
    segs
}

/// Rasterize a set of plane segments into a layer image via even-odd scanline
/// fill. `origin_mm` is the (x,y) world coordinate of pixel (0,0); `px_per_mm`
/// is the display scale.
pub fn rasterize(
    segs: &[Seg],
    width: u32,
    height: u32,
    origin_mm: [f32; 2],
    px_per_mm: [f32; 2],
) -> LayerImage {
    let mut img = LayerImage::new(width, height);
    if segs.is_empty()
        || width == 0
        || height == 0
        || !origin_mm[0].is_finite()
        || !origin_mm[1].is_finite()
        || !px_per_mm[0].is_finite()
        || !px_per_mm[1].is_finite()
        || px_per_mm[0] <= 0.0
        || px_per_mm[1] <= 0.0
    {
        return img;
    }
    // Bucket segment crossings by row instead of testing every segment on
    // every row. Each candidate row repeats the exact per-row test of the
    // plain scanline, so the output is identical.
    let row_y = |py: u32| origin_mm[1] + (py as f32 + 0.5) / px_per_mm[1];
    let mut rows: Vec<Vec<f32>> = vec![Vec::new(); height as usize];
    for s in segs {
        if !s.a[0].is_finite() || !s.a[1].is_finite() || !s.b[0].is_finite() || !s.b[1].is_finite()
        {
            continue;
        }
        let (y0, y1) = (s.a[1], s.b[1]);
        let (lo, hi) = (y0.min(y1), y0.max(y1));
        let first = ((lo - origin_mm[1]) * px_per_mm[1] - 0.5).floor() - 1.0;
        let last = ((hi - origin_mm[1]) * px_per_mm[1] - 0.5).ceil() + 1.0;
        if !first.is_finite() || !last.is_finite() || last < 0.0 || first >= height as f32 {
            continue;
        }
        let first = first.max(0.0) as u32;
        let last = (last as i64).min(i64::from(height) - 1) as u32;
        for py in first..=last {
            let wy = row_y(py);
            if !wy.is_finite() {
                continue;
            }
            if (y0 <= wy && y1 > wy) || (y1 <= wy && y0 > wy) {
                let dy = y1 - y0;
                if !dy.is_finite() || dy == 0.0 {
                    continue;
                }
                let tt = (wy - y0) / dy;
                let x = s.a[0] + (s.b[0] - s.a[0]) * tt;
                if x.is_finite() {
                    rows[py as usize].push(x);
                }
            }
        }
    }
    let pixels = img.pixels.raw_mut();
    for (py, xs) in rows.iter_mut().enumerate() {
        let py = py as u32;
        xs.sort_by(f32::total_cmp);
        let mut i = 0;
        while i + 1 < xs.len() {
            let xa = (xs[i] - origin_mm[0]) * px_per_mm[0];
            let xb = (xs[i + 1] - origin_mm[0]) * px_per_mm[0];
            // Fill pixel x whose centre (x + 0.5) lies in [xa, xb).
            let start = (xa - 0.5).ceil().max(0.0) as i64;
            let end = (xb - 0.5).ceil().min(width as f32).max(0.0) as i64;
            if start < end {
                let row = (py * width) as usize;
                pixels[row + start as usize..row + end as usize].fill(0xFF);
            }
            i += 2;
        }
    }
    img
}

/// A plane-triangle intersection segment directed along
/// `triangle_normal × (0, 0, 1)`. `winding` is +1 when the contour direction
/// goes toward +Y (`b[1] > a[1]`) and -1 when it goes toward -Y (`b[1] < a[1]`).
#[derive(Clone, Copy, Debug)]
pub struct OrientedSeg {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub winding: i32,
}

/// Oriented counterpart of [`slice_at_z`] for consistently oriented closed
/// shells (cavity shells oriented inward relative to their solid).
pub fn slice_at_z_oriented(mesh: &Mesh, z: f32) -> Vec<OrientedSeg> {
    if !z.is_finite() {
        return Vec::new();
    }
    let mut segs = Vec::new();
    for t in &mesh.tris {
        let e1 = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
        let e2 = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
        let normal = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let direction = [normal[1], -normal[0]];
        if !direction.iter().all(|value| value.is_finite())
            || (direction[0] == 0.0 && direction[1] == 0.0)
        {
            continue;
        }
        let mut pts: Vec<[f32; 2]> = Vec::with_capacity(2);
        for e in 0..3 {
            let p = t[e];
            let q = t[(e + 1) % 3];
            if !p.iter().all(|c| c.is_finite()) || !q.iter().all(|c| c.is_finite()) {
                continue;
            }
            let (zp, zq) = (p[2], q[2]);
            if (zp <= z && zq > z) || (zq <= z && zp > z) {
                let d = zq - zp;
                if !d.is_finite() || d.abs() < f32::EPSILON {
                    continue;
                }
                let tt = ((z - zp) / d).clamp(0.0, 1.0);
                let x = p[0] + (q[0] - p[0]) * tt;
                let y = p[1] + (q[1] - p[1]) * tt;
                if x.is_finite() && y.is_finite() {
                    pts.push([x, y]);
                }
            }
        }
        if pts.len() == 2 {
            let along =
                (pts[1][0] - pts[0][0]) * direction[0] + (pts[1][1] - pts[0][1]) * direction[1];
            if !along.is_finite() || along == 0.0 {
                continue;
            }
            let (a, b) = if along > 0.0 {
                (pts[0], pts[1])
            } else {
                (pts[1], pts[0])
            };
            let winding = if b[1] > a[1] {
                1
            } else if b[1] < a[1] {
                -1
            } else {
                0
            };
            if winding != 0 {
                segs.push(OrientedSeg { a, b, winding });
            }
        }
    }
    segs
}

/// Nonzero-winding scanline fill. Fills the union of overlapping closed
/// shells and leaves oppositely oriented cavity shells empty, using the same
/// pixel-centre coverage rule and finite checks as [`rasterize`].
pub fn rasterize_nonzero(
    segs: &[OrientedSeg],
    width: u32,
    height: u32,
    origin_mm: [f32; 2],
    px_per_mm: [f32; 2],
) -> LayerImage {
    let mut img = LayerImage::new(width, height);
    if segs.is_empty()
        || width == 0
        || height == 0
        || !origin_mm[0].is_finite()
        || !origin_mm[1].is_finite()
        || !px_per_mm[0].is_finite()
        || !px_per_mm[1].is_finite()
        || px_per_mm[0] <= 0.0
        || px_per_mm[1] <= 0.0
    {
        return img;
    }
    let row_y = |py: u32| origin_mm[1] + (py as f32 + 0.5) / px_per_mm[1];
    let mut rows: Vec<Vec<(f32, i32)>> = vec![Vec::new(); height as usize];
    for s in segs {
        if s.winding == 0
            || !s.a[0].is_finite()
            || !s.a[1].is_finite()
            || !s.b[0].is_finite()
            || !s.b[1].is_finite()
        {
            continue;
        }
        let (y0, y1) = (s.a[1], s.b[1]);
        let (lo, hi) = (y0.min(y1), y0.max(y1));
        let first = ((lo - origin_mm[1]) * px_per_mm[1] - 0.5).floor() - 1.0;
        let last = ((hi - origin_mm[1]) * px_per_mm[1] - 0.5).ceil() + 1.0;
        if !first.is_finite() || !last.is_finite() || last < 0.0 || first >= height as f32 {
            continue;
        }
        let first = first.max(0.0) as u32;
        let last = (last as i64).min(i64::from(height) - 1) as u32;
        for py in first..=last {
            let wy = row_y(py);
            if !wy.is_finite() {
                continue;
            }
            if (y0 <= wy && y1 > wy) || (y1 <= wy && y0 > wy) {
                let dy = y1 - y0;
                if !dy.is_finite() || dy == 0.0 {
                    continue;
                }
                let tt = (wy - y0) / dy;
                let x = s.a[0] + (s.b[0] - s.a[0]) * tt;
                if x.is_finite() {
                    rows[py as usize].push((x, s.winding));
                }
            }
        }
    }
    let pixels = img.pixels.raw_mut();
    for (py, crossings) in rows.iter_mut().enumerate() {
        let py = py as u32;
        crossings.sort_by(|left, right| left.0.total_cmp(&right.0));
        let mut winding = 0_i64;
        let mut span_xa = 0.0_f32;
        let mut i = 0;
        while i < crossings.len() {
            let previous_winding = winding;
            let x = crossings[i].0;
            winding += i64::from(crossings[i].1);
            i += 1;
            while i < crossings.len() && crossings[i].0 == x {
                winding += i64::from(crossings[i].1);
                i += 1;
            }
            if previous_winding == 0 && winding != 0 {
                span_xa = x;
            } else if previous_winding != 0 && winding == 0 {
                let xa = (span_xa - origin_mm[0]) * px_per_mm[0];
                let xb = (x - origin_mm[0]) * px_per_mm[0];
                let start = (xa - 0.5).ceil().max(0.0) as i64;
                let end = (xb - 0.5).ceil().min(width as f32).max(0.0) as i64;
                if start < end {
                    let row = (py * width) as usize;
                    pixels[row + start as usize..row + end as usize].fill(0xFF);
                }
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plain per-row scanline the bucketed rasterizer must match exactly.
    fn rasterize_reference(
        segs: &[Seg],
        width: u32,
        height: u32,
        origin_mm: [f32; 2],
        px_per_mm: [f32; 2],
    ) -> LayerImage {
        let mut img = LayerImage::new(width, height);
        for py in 0..height {
            // sample at pixel centre
            let wy = origin_mm[1] + (py as f32 + 0.5) / px_per_mm[1];
            if !wy.is_finite() {
                continue;
            }
            let mut xs: Vec<f32> = Vec::new();
            for s in segs {
                if !s.a[0].is_finite()
                    || !s.a[1].is_finite()
                    || !s.b[0].is_finite()
                    || !s.b[1].is_finite()
                {
                    continue;
                }
                let (y0, y1) = (s.a[1], s.b[1]);
                if (y0 <= wy && y1 > wy) || (y1 <= wy && y0 > wy) {
                    let dy = y1 - y0;
                    if !dy.is_finite() || dy == 0.0 {
                        continue;
                    }
                    let tt = (wy - y0) / dy;
                    let x = s.a[0] + (s.b[0] - s.a[0]) * tt;
                    if x.is_finite() {
                        xs.push(x);
                    }
                }
            }
            xs.sort_by(f32::total_cmp);
            let mut i = 0;
            while i + 1 < xs.len() {
                let xa = (xs[i] - origin_mm[0]) * px_per_mm[0];
                let xb = (xs[i + 1] - origin_mm[0]) * px_per_mm[0];
                // Fill pixel x whose centre (x + 0.5) lies in [xa, xb).
                let start = (xa - 0.5).ceil().max(0.0) as i64;
                let end = (xb - 0.5).ceil().min(width as f32).max(0.0) as i64;
                for x in start..end {
                    if x >= 0 && (x as u32) < width {
                        img.pixels[(py * width + x as u32) as usize] = 0xFF;
                    }
                }
                i += 2;
            }
        }
        img
    }

    #[test]
    fn slicer_backend_values_parse_and_display() {
        assert_eq!(SlicerBackend::default(), SlicerBackend::Auto);
        for backend in [SlicerBackend::Auto, SlicerBackend::Cpu, SlicerBackend::Gpu] {
            assert_eq!(backend.to_string().parse(), Ok(backend));
        }
        assert!("software".parse::<SlicerBackend>().is_err());
    }

    #[test]
    fn bucketed_raster_matches_reference() {
        let mut state = 0x2545_f491_u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 10_000) as f32 / 100.0 - 10.0
        };
        for round in 0..20 {
            // Random closed polygons, including ones crossing the image edge.
            let mut segs = Vec::new();
            for _ in 0..(3 + round) {
                let points: Vec<[f32; 2]> = (0..7).map(|_| [next(), next()]).collect();
                for i in 0..points.len() {
                    segs.push(Seg {
                        a: points[i],
                        b: points[(i + 1) % points.len()],
                    });
                }
            }
            for (origin, scale) in [([0.0, 0.0], [2.0, 2.0]), ([-0.13, 0.07], [3.7, 2.9])] {
                let fast = rasterize(&segs, 160, 120, origin, scale);
                let reference = rasterize_reference(&segs, 160, 120, origin, scale);
                assert_eq!(fast.pixels, reference.pixels, "round {round}");
            }
        }
    }

    /// Axis-aligned cube [0,10]^3 as 12 triangles.
    fn cube() -> Mesh {
        let v = [
            [0., 0., 0.],
            [10., 0., 0.],
            [10., 10., 0.],
            [0., 10., 0.],
            [0., 0., 10.],
            [10., 0., 10.],
            [10., 10., 10.],
            [0., 10., 10.],
        ];
        let quad =
            |a: usize, b: usize, c: usize, d: usize| vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]];
        let mut tris = Vec::new();
        tris.extend(quad(0, 1, 2, 3)); // bottom
        tris.extend(quad(4, 5, 6, 7)); // top
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        Mesh { tris }
    }

    #[test]
    fn cube_slices_to_filled_square() {
        let m = cube();
        let segs = slice_at_z(&m, 5.0);
        assert!(segs.len() >= 4, "expected a closed contour, got {segs:?}");
        // 1 px per mm, origin at world (0,0): [0,10]x[0,10] -> exactly 100 pixels
        let img = rasterize(&segs, 12, 12, [0.0, 0.0], [1.0, 1.0]);
        assert_eq!(img.nonzero(), 100);
    }

    #[test]
    fn subpixel_span_uses_pixel_centres() {
        // Rectangle [0.1, 1.9] x [0.0, 1.0] covers pixel centres 0.5 and 1.5 -> 2 pixels.
        let segs = vec![
            Seg {
                a: [0.1, 0.0],
                b: [0.1, 1.0],
            },
            Seg {
                a: [1.9, 0.0],
                b: [1.9, 1.0],
            },
        ];
        let img = rasterize(&segs, 4, 2, [0.0, 0.0], [1.0, 1.0]);
        assert_eq!(img.nonzero(), 2);
        assert_eq!(img.pixels[0], 0xFF);
        assert_eq!(img.pixels[1], 0xFF);
        assert_eq!(img.pixels[2], 0x00);
    }

    #[test]
    fn non_finite_and_degenerate_inputs_do_not_panic() {
        let m = cube();
        assert!(slice_at_z(&m, f32::NAN).is_empty());
        assert!(slice_at_z(&m, f32::INFINITY).is_empty());

        let bad_mesh = Mesh {
            tris: vec![[[f32::NAN, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]]],
        };
        assert!(slice_at_z(&bad_mesh, 0.5).is_empty());

        let bad_segs = vec![
            Seg {
                a: [f32::NAN, 0.0],
                b: [1.0, 1.0],
            },
            Seg {
                a: [0.0, f32::INFINITY],
                b: [1.0, 1.0],
            },
        ];
        let img = rasterize(&bad_segs, 4, 4, [0.0, 0.0], [1.0, 1.0]);
        assert_eq!(img.nonzero(), 0);

        let good_segs = slice_at_z(&m, 5.0);
        assert_eq!(
            rasterize(&good_segs, 4, 4, [f32::NAN, 0.0], [1.0, 1.0]).nonzero(),
            0
        );
        assert_eq!(
            rasterize(&good_segs, 4, 4, [0.0, 0.0], [f32::NAN, 1.0]).nonzero(),
            0
        );
        assert_eq!(
            rasterize(&good_segs, 4, 4, [0.0, 0.0], [0.0, 1.0]).nonzero(),
            0
        );
        assert_eq!(
            rasterize(&good_segs, 4, 4, [0.0, 0.0], [-1.0, 1.0]).nonzero(),
            0
        );
    }

    #[test]
    fn above_top_is_empty() {
        let m = cube();
        assert!(slice_at_z(&m, 20.0).is_empty());
    }

    fn outward_box(lo: [f32; 3], hi: [f32; 3]) -> Mesh {
        let v = [
            [lo[0], lo[1], lo[2]],
            [hi[0], lo[1], lo[2]],
            [hi[0], hi[1], lo[2]],
            [lo[0], hi[1], lo[2]],
            [lo[0], lo[1], hi[2]],
            [hi[0], lo[1], hi[2]],
            [hi[0], hi[1], hi[2]],
            [lo[0], hi[1], hi[2]],
        ];
        let quad =
            |a: usize, b: usize, c: usize, d: usize| vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]];
        let mut tris = Vec::new();
        tris.extend(quad(0, 3, 2, 1));
        tris.extend(quad(4, 5, 6, 7));
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        Mesh { tris }
    }

    #[test]
    fn oriented_nonzero_fill_square_overlap_and_hole() {
        let square = outward_box([2.0, 3.0, 0.0], [12.0, 13.0, 10.0]);
        let segs = slice_at_z_oriented(&square, 5.0);
        assert!(segs
            .iter()
            .any(|s| { (s.a[0] - 2.0).abs() < 1.0e-4 && s.b[1] > s.a[1] && s.winding == 1 }));
        let image = rasterize_nonzero(&segs, 20, 20, [0.0, 0.0], [1.0, 1.0]);
        assert_eq!(image.nonzero(), 100);
        assert_eq!(image.pixels[(8 * 20 + 7) as usize], 0xFF);
        assert_eq!(image.pixels[0], 0);

        let mut overlapping = square;
        overlapping
            .tris
            .extend(outward_box([7.0, 5.0, 0.0], [17.0, 15.0, 10.0]).tris);
        let union = rasterize_nonzero(
            &slice_at_z_oriented(&overlapping, 5.0),
            20,
            20,
            [0.0, 0.0],
            [1.0, 1.0],
        );
        // 10x10 square [2,12)x[3,13) union [7,17)x[5,15): overlap is 5x8 = 40.
        assert_eq!(union.nonzero(), 100 + 100 - 40);
        assert_eq!(union.pixels[(9 * 20 + 10) as usize], 0xFF);
        assert_eq!(union.pixels[(4 * 20 + 3) as usize], 0xFF);
        assert_eq!(union.pixels[(14 * 20 + 16) as usize], 0xFF);
        assert_eq!(union.pixels[(18 * 20 + 18) as usize], 0);

        let mut with_hole = outward_box([0.0, 0.0, 0.0], [20.0, 20.0, 10.0]);
        with_hole.tris.extend(
            outward_box([5.0, 5.0, -2.0], [15.0, 15.0, 12.0])
                .tris
                .into_iter()
                .map(|[a, b, c]| [a, c, b]),
        );
        let holed = rasterize_nonzero(
            &slice_at_z_oriented(&with_hole, 5.0),
            20,
            20,
            [0.0, 0.0],
            [1.0, 1.0],
        );
        assert_eq!(holed.nonzero(), 300);
        assert_eq!(holed.pixels[(10 * 20 + 10) as usize], 0);
        assert_eq!(holed.pixels[(10 * 20 + 2) as usize], 0xFF);
    }

    #[test]
    fn oriented_nonzero_rejects_non_finite_inputs() {
        let square = outward_box([0.0, 0.0, 0.0], [4.0, 4.0, 4.0]);
        assert!(slice_at_z_oriented(&square, f32::NAN).is_empty());
        let segs = slice_at_z_oriented(&square, 2.0);
        assert_eq!(
            rasterize_nonzero(&segs, 4, 4, [f32::NAN, 0.0], [1.0, 1.0]).nonzero(),
            0
        );
        let bad = [OrientedSeg {
            a: [f32::INFINITY, 0.0],
            b: [1.0, 2.0],
            winding: 1,
        }];
        assert_eq!(
            rasterize_nonzero(&bad, 4, 4, [0.0, 0.0], [1.0, 1.0]).nonzero(),
            0
        );
    }
}
