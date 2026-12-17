//! Small CPU-rendered 3D inset for the layer preview.
//!
//! The model and its supports are rasterized once into a tiny depth buffer from a fixed
//! three-quarter view. Each pixel remembers its height, so moving the layer slider only
//! recolours that buffer (cured part bright, part still to print dim); no mesh is
//! re-processed and the GPU renderer is not involved.

use eframe::egui;

pub const WIDTH: usize = 360;
pub const HEIGHT: usize = 440;

const YAW_DEG: f32 = 35.0;
const PITCH_DEG: f32 = 22.0;
const MARGIN_PX: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Empty,
    Model,
    Support,
}

pub struct Support {
    pub position: [f32; 3],
    pub radius_mm: f32,
}

pub struct MiniView {
    depth: Vec<f32>,
    height_mm: Vec<f32>,
    shade: Vec<u8>,
    kind: Vec<Kind>,
    // Supports live in their own layer so thin pillars in front of the model do not hide it.
    support_depth: Vec<f32>,
    support_height_mm: Vec<f32>,
    projector: Projector,
    pub footprint: [[f32; 2]; 2],
}

#[derive(Clone, Copy)]
struct Projector {
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    scale: f32,
    offset: [f32; 2],
}

impl Projector {
    /// Returns (x, y, depth) in buffer pixels; larger depth is farther away.
    fn project(&self, p: [f32; 3]) -> [f32; 3] {
        let x = dot(p, self.right) * self.scale + self.offset[0];
        let y = -dot(p, self.up) * self.scale + self.offset[1];
        [x, y, dot(p, self.forward)]
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length <= f32::EPSILON {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / length, v[1] / length, v[2] / length]
    }
}

impl MiniView {
    /// Renders `triangles` (world millimetres, Z up) and `supports` into a small buffer.
    pub fn render(triangles: &[[[f32; 3]; 3]], supports: &[Support]) -> Self {
        let yaw = YAW_DEG.to_radians();
        let pitch = PITCH_DEG.to_radians();
        let forward = normalized([
            -pitch.cos() * yaw.cos(),
            -pitch.cos() * yaw.sin(),
            -pitch.sin(),
        ]);
        let right = normalized(cross(forward, [0.0, 0.0, 1.0]));
        let up = cross(right, forward);

        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for triangle in triangles {
            for vertex in triangle {
                for axis in 0..3 {
                    lo[axis] = lo[axis].min(vertex[axis]);
                    hi[axis] = hi[axis].max(vertex[axis]);
                }
            }
        }
        if !lo.iter().chain(hi.iter()).all(|value| value.is_finite()) {
            lo = [0.0; 3];
            hi = [1.0; 3];
        }
        lo[2] = lo[2].min(0.0);
        // Frame the model (supports stay under it) and a small floor margin around it.
        let floor = 4.0;
        let frame_lo = [lo[0] - floor, lo[1] - floor, lo[2]];
        let frame_hi = [hi[0] + floor, hi[1] + floor, hi[2]];
        let corners: Vec<[f32; 3]> = (0..8)
            .map(|index| {
                [
                    if index & 1 == 0 {
                        frame_lo[0]
                    } else {
                        frame_hi[0]
                    },
                    if index & 2 == 0 {
                        frame_lo[1]
                    } else {
                        frame_hi[1]
                    },
                    if index & 4 == 0 {
                        frame_lo[2]
                    } else {
                        frame_hi[2]
                    },
                ]
            })
            .collect();
        let raw = Projector {
            right,
            up,
            forward,
            scale: 1.0,
            offset: [0.0, 0.0],
        };
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for corner in &corners {
            let point = raw.project(*corner);
            min[0] = min[0].min(point[0]);
            min[1] = min[1].min(point[1]);
            max[0] = max[0].max(point[0]);
            max[1] = max[1].max(point[1]);
        }
        let span = [(max[0] - min[0]).max(1e-3), (max[1] - min[1]).max(1e-3)];
        let scale = ((WIDTH as f32 - 2.0 * MARGIN_PX) / span[0])
            .min((HEIGHT as f32 - 2.0 * MARGIN_PX) / span[1]);
        let projector = Projector {
            scale,
            offset: [
                (WIDTH as f32 - span[0] * scale) * 0.5 - min[0] * scale,
                (HEIGHT as f32 - span[1] * scale) * 0.5 - min[1] * scale,
            ],
            ..raw
        };

        let pixels = WIDTH * HEIGHT;
        let mut view = Self {
            depth: vec![f32::INFINITY; pixels],
            height_mm: vec![0.0; pixels],
            shade: vec![0; pixels],
            kind: vec![Kind::Empty; pixels],
            support_depth: vec![f32::INFINITY; pixels],
            support_height_mm: vec![0.0; pixels],
            projector,
            footprint: [[lo[0], lo[1]], [hi[0], hi[1]]],
        };
        let light = normalized([0.35, -0.45, 0.82]);
        for triangle in triangles {
            let normal = normalized(cross(
                [
                    triangle[1][0] - triangle[0][0],
                    triangle[1][1] - triangle[0][1],
                    triangle[1][2] - triangle[0][2],
                ],
                [
                    triangle[2][0] - triangle[0][0],
                    triangle[2][1] - triangle[0][1],
                    triangle[2][2] - triangle[0][2],
                ],
            ));
            let facing = if dot(normal, forward) > 0.0 {
                [-normal[0], -normal[1], -normal[2]]
            } else {
                normal
            };
            let lambert = dot(facing, light).max(0.0);
            let shade = (70.0 + 185.0 * lambert).min(255.0) as u8;
            view.fill_triangle(triangle, shade, Kind::Model);
        }
        for support in supports {
            view.draw_support(support);
        }
        view
    }

    pub fn project_world(&self, point: [f32; 3]) -> [f32; 2] {
        let projected = self.projector.project(point);
        [projected[0], projected[1]]
    }

    fn put(&mut self, x: i32, y: i32, depth: f32, height: f32, shade: u8, kind: Kind) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
            return;
        }
        let index = y as usize * WIDTH + x as usize;
        if kind == Kind::Support {
            if depth < self.support_depth[index] {
                self.support_depth[index] = depth;
                self.support_height_mm[index] = height;
            }
            return;
        }
        if depth < self.depth[index] {
            self.depth[index] = depth;
            self.height_mm[index] = height;
            self.shade[index] = shade;
            self.kind[index] = kind;
        }
    }

    fn fill_triangle(&mut self, triangle: &[[f32; 3]; 3], shade: u8, kind: Kind) {
        let a = self.projector.project(triangle[0]);
        let b = self.projector.project(triangle[1]);
        let c = self.projector.project(triangle[2]);
        let min_x = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let max_x = a[0].max(b[0]).max(c[0]).ceil().min(WIDTH as f32 - 1.0) as i32;
        let min_y = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let max_y = a[1].max(b[1]).max(c[1]).ceil().min(HEIGHT as f32 - 1.0) as i32;
        if min_x > max_x || min_y > max_y {
            return;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            return;
        }
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -0.02 || w1 < -0.02 || w2 < -0.02 {
                    continue;
                }
                let depth = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let height = w0 * triangle[0][2] + w1 * triangle[1][2] + w2 * triangle[2][2];
                self.put(x, y, depth - 0.05, height, shade, kind);
            }
        }
    }

    fn draw_support(&mut self, support: &Support) {
        let top = support.position;
        let steps = ((top[2].max(0.0)) * self.projector.scale * 1.5)
            .ceil()
            .max(2.0) as i32;
        let half = ((support.radius_mm * self.projector.scale * 0.5).round() as i32).clamp(0, 1);
        for step in 0..=steps {
            let z = top[2] * step as f32 / steps as f32;
            let p = self.projector.project([top[0], top[1], z]);
            for dx in -half..=half {
                self.put(
                    p[0].round() as i32 + dx,
                    p[1].round() as i32,
                    p[2] - 0.2,
                    z,
                    200,
                    Kind::Support,
                );
            }
        }
    }

    /// Colours the buffer for the given slice height: printed so far is bright, the rest dim.
    pub fn color_image(&self, slice_height_mm: f32) -> egui::ColorImage {
        let mut pixels = Vec::with_capacity(WIDTH * HEIGHT);
        for index in 0..WIDTH * HEIGHT {
            let model = (self.kind[index] == Kind::Model).then(|| {
                let shade = f32::from(self.shade[index]) / 255.0;
                if self.height_mm[index] <= slice_height_mm + 0.02 {
                    [
                        120.0 + 120.0 * shade,
                        80.0 + 80.0 * shade,
                        150.0 + 105.0 * shade,
                    ]
                } else {
                    [
                        28.0 + 40.0 * shade,
                        20.0 + 28.0 * shade,
                        40.0 + 50.0 * shade,
                    ]
                }
            });
            let support = self.support_depth[index].is_finite().then(|| {
                let color = if self.support_height_mm[index] <= slice_height_mm + 0.02 {
                    crate::theme::TEXT
                } else {
                    crate::theme::MUTED
                };
                [
                    f32::from(color.r()),
                    f32::from(color.g()),
                    f32::from(color.b()),
                ]
            });
            let color = match (model, support) {
                (None, None) => egui::Color32::TRANSPARENT,
                (Some(model), None) => rgb(model),
                (None, Some(support)) => rgb(support),
                (Some(model), Some(support)) => {
                    if self.support_depth[index] < self.depth[index] {
                        let mix = |a: f32, b: f32| a * 0.6 + b * 0.4;
                        rgb([
                            mix(model[0], support[0]),
                            mix(model[1], support[1]),
                            mix(model[2], support[2]),
                        ])
                    } else {
                        rgb(model)
                    }
                }
            };
            pixels.push(color);
        }
        egui::ColorImage::new([WIDTH, HEIGHT], pixels)
    }
}

fn rgb(value: [f32; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(value[0] as u8, value[1] as u8, value[2] as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32) -> Vec<[[f32; 3]; 3]> {
        let v = |x: f32, y: f32, z: f32| [x * size, y * size, z * size];
        let quad = |a, b, c, d| vec![[a, b, c], [a, c, d]];
        let mut tris = Vec::new();
        tris.extend(quad(
            v(0., 0., 0.),
            v(1., 0., 0.),
            v(1., 1., 0.),
            v(0., 1., 0.),
        ));
        tris.extend(quad(
            v(0., 0., 1.),
            v(1., 0., 1.),
            v(1., 1., 1.),
            v(0., 1., 1.),
        ));
        tris.extend(quad(
            v(0., 0., 0.),
            v(1., 0., 0.),
            v(1., 0., 1.),
            v(0., 0., 1.),
        ));
        tris.extend(quad(
            v(0., 1., 0.),
            v(1., 1., 0.),
            v(1., 1., 1.),
            v(0., 1., 1.),
        ));
        tris.extend(quad(
            v(0., 0., 0.),
            v(0., 1., 0.),
            v(0., 1., 1.),
            v(0., 0., 1.),
        ));
        tris.extend(quad(
            v(1., 0., 0.),
            v(1., 1., 0.),
            v(1., 1., 1.),
            v(1., 0., 1.),
        ));
        tris
    }

    #[test]
    fn model_and_supports_are_rendered_and_split_by_slice_height() {
        let supports = [Support {
            position: [5.0, 5.0, 8.0],
            radius_mm: 0.3,
        }];
        let view = MiniView::render(&cube(10.0), &supports);
        let low = view.color_image(0.0);
        let high = view.color_image(100.0);
        let opaque = |image: &egui::ColorImage| {
            image
                .pixels()
                .iter()
                .filter(|pixel| **pixel != egui::Color32::TRANSPARENT)
                .count()
        };
        assert!(opaque(&high) > 500, "cube must cover pixels");
        assert_eq!(opaque(&low), opaque(&high));
        assert_ne!(
            low.pixels(),
            high.pixels(),
            "slice height must recolour the buffer"
        );
    }

    #[test]
    fn support_pixels_use_dark_charcoal_palette() {
        let supports = [Support {
            position: [0.0, 0.0, 8.0],
            radius_mm: 0.3,
        }];
        let view = MiniView::render(&[], &supports);
        assert!(view
            .color_image(100.0)
            .pixels()
            .iter()
            .any(|pixel| *pixel == crate::theme::TEXT));
        assert!(view
            .color_image(0.0)
            .pixels()
            .iter()
            .any(|pixel| *pixel == crate::theme::MUTED));
    }

    #[test]
    fn empty_input_does_not_panic() {
        let view = MiniView::render(&[], &[]);
        assert_eq!(view.color_image(1.0).pixels().len(), WIDTH * HEIGHT);
    }
}
