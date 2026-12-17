use crate::tools::{ToolbarTool, WorkspaceTab};
use eframe::egui;

pub fn paint(
    painter: &egui::Painter,
    tool: ToolbarTool,
    button_rect: egui::Rect,
    color: egui::Color32,
) {
    let rect = egui::Rect::from_center_size(button_rect.center(), egui::vec2(22.0, 22.0));
    let stroke = egui::Stroke::new(1.6, color);
    match tool {
        ToolbarTool::Open => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.1, 0.3], [0.4, 0.3], [0.5, 0.4], [0.9, 0.4]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.9, 0.4], [0.82, 0.85], [0.1, 0.85], [0.1, 0.3]],
            );
            line(painter, rect, stroke, [0.5, 0.52], [0.5, 0.75]);
            line(painter, rect, stroke, [0.38, 0.635], [0.62, 0.635]);
        }
        ToolbarTool::Undo | ToolbarTool::Redo => {
            let mirror = tool == ToolbarTool::Redo;
            let points = [
                [0.82, 0.3],
                [0.48, 0.3],
                [0.2, 0.55],
                [0.48, 0.8],
                [0.82, 0.8],
            ];
            lines(painter, rect, stroke, &mirrored(points, mirror));
            lines(
                painter,
                rect,
                stroke,
                &mirrored([[0.38, 0.36], [0.2, 0.55], [0.4, 0.7]], mirror),
            );
        }
        ToolbarTool::Move => {
            line(painter, rect, stroke, [0.5, 0.12], [0.5, 0.88]);
            line(painter, rect, stroke, [0.12, 0.5], [0.88, 0.5]);
            lines(
                painter,
                rect,
                stroke,
                &[[0.36, 0.26], [0.5, 0.12], [0.64, 0.26]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.36, 0.74], [0.5, 0.88], [0.64, 0.74]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.26, 0.36], [0.12, 0.5], [0.26, 0.64]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.74, 0.36], [0.88, 0.5], [0.74, 0.64]],
            );
        }
        ToolbarTool::Rotate | ToolbarTool::Rotate90 => {
            lines(
                painter,
                rect,
                stroke,
                &[
                    [0.28, 0.22],
                    [0.12, 0.42],
                    [0.15, 0.65],
                    [0.34, 0.83],
                    [0.58, 0.88],
                    [0.8, 0.75],
                    [0.88, 0.53],
                    [0.78, 0.3],
                    [0.58, 0.15],
                ],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.42, 0.15], [0.58, 0.15], [0.56, 0.32]],
            );
        }
        ToolbarTool::Scale => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.12, 0.4], [0.12, 0.12], [0.4, 0.12]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.6, 0.88], [0.88, 0.88], [0.88, 0.6]],
            );
            line(painter, rect, stroke, [0.28, 0.72], [0.78, 0.22]);
            lines(
                painter,
                rect,
                stroke,
                &[[0.52, 0.22], [0.78, 0.22], [0.78, 0.48]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.52, 0.72], [0.28, 0.72], [0.28, 0.46]],
            );
        }
        ToolbarTool::AutoOrient => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.5, 0.1], [0.9, 0.8], [0.1, 0.8], [0.5, 0.1]],
            );
            line(painter, rect, stroke, [0.5, 0.28], [0.5, 0.65]);
            lines(
                painter,
                rect,
                stroke,
                &[[0.35, 0.45], [0.5, 0.28], [0.65, 0.45]],
            );
        }
        ToolbarTool::FitToPlate => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.12, 0.4], [0.12, 0.12], [0.4, 0.12]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.88, 0.6], [0.88, 0.88], [0.6, 0.88]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[
                    [0.28, 0.28],
                    [0.72, 0.28],
                    [0.72, 0.72],
                    [0.28, 0.72],
                    [0.28, 0.28],
                ],
            );
        }
        ToolbarTool::DropOnPlate => {
            line(painter, rect, stroke, [0.5, 0.1], [0.5, 0.67]);
            lines(
                painter,
                rect,
                stroke,
                &[[0.3, 0.46], [0.5, 0.67], [0.7, 0.46]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[
                    [0.12, 0.82],
                    [0.5, 0.68],
                    [0.88, 0.82],
                    [0.5, 0.96],
                    [0.12, 0.82],
                ],
            );
        }
        ToolbarTool::AutoArrange => {
            for start in [0.15, 0.5, 0.85] {
                line(painter, rect, stroke, [start, 0.15], [start, 0.85]);
                line(painter, rect, stroke, [0.15, start], [0.85, start]);
            }
        }
        ToolbarTool::Hollow => {
            painter.circle_stroke(rect.center(), rect.width() * 0.43, stroke);
            painter.circle_stroke(rect.center(), rect.width() * 0.23, stroke);
        }
        ToolbarTool::Supports | ToolbarTool::ManualSupports => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.12, 0.25], [0.62, 0.25], [0.88, 0.45]],
            );
            line(painter, rect, stroke, [0.18, 0.86], [0.88, 0.86]);
            for x in [0.28, 0.5, 0.72] {
                line(painter, rect, stroke, [x, 0.38], [x, 0.86]);
                lines(
                    painter,
                    rect,
                    stroke,
                    &[[x - 0.08, 0.38], [x, 0.25], [x + 0.08, 0.38]],
                );
            }
        }
        ToolbarTool::Slice => {
            for y in [0.22, 0.5, 0.78] {
                lines(
                    painter,
                    rect,
                    stroke,
                    &[
                        [0.12, y],
                        [0.5, y - 0.1],
                        [0.88, y],
                        [0.5, y + 0.1],
                        [0.12, y],
                    ],
                );
            }
        }
        ToolbarTool::Export => {
            line(painter, rect, stroke, [0.5, 0.1], [0.5, 0.62]);
            lines(
                painter,
                rect,
                stroke,
                &[[0.3, 0.42], [0.5, 0.62], [0.7, 0.42]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[[0.15, 0.58], [0.15, 0.86], [0.85, 0.86], [0.85, 0.58]],
            );
        }
    }
}

pub fn paint_workspace(
    painter: &egui::Painter,
    tab: WorkspaceTab,
    button_rect: egui::Rect,
    color: egui::Color32,
) {
    let rect = egui::Rect::from_center_size(button_rect.center(), egui::vec2(22.0, 22.0));
    let stroke = egui::Stroke::new(1.6, color);
    match tab {
        WorkspaceTab::Prepare => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.5, 0.1], [0.88, 0.3], [0.5, 0.5], [0.12, 0.3], [0.5, 0.1]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[
                    [0.12, 0.3],
                    [0.12, 0.7],
                    [0.5, 0.9],
                    [0.88, 0.7],
                    [0.88, 0.3],
                ],
            );
            line(painter, rect, stroke, [0.5, 0.5], [0.5, 0.9]);
        }
        WorkspaceTab::Preview => {
            for y in [0.25, 0.5, 0.75] {
                lines(
                    painter,
                    rect,
                    stroke,
                    &[
                        [0.12, y],
                        [0.5, y - 0.12],
                        [0.88, y],
                        [0.5, y + 0.12],
                        [0.12, y],
                    ],
                );
            }
        }
        WorkspaceTab::Print => {
            lines(
                painter,
                rect,
                stroke,
                &[[0.25, 0.45], [0.25, 0.15], [0.75, 0.15], [0.75, 0.45]],
            );
            lines(
                painter,
                rect,
                stroke,
                &[
                    [0.12, 0.45],
                    [0.88, 0.45],
                    [0.88, 0.82],
                    [0.12, 0.82],
                    [0.12, 0.45],
                ],
            );
            line(painter, rect, stroke, [0.3, 0.62], [0.7, 0.62]);
            line(painter, rect, stroke, [0.3, 0.75], [0.6, 0.75]);
        }
    }
}

fn mirrored<const N: usize>(mut points: [[f32; 2]; N], mirror: bool) -> [[f32; 2]; N] {
    if mirror {
        for point in &mut points {
            point[0] = 1.0 - point[0];
        }
    }
    points
}

fn point(rect: egui::Rect, point: [f32; 2]) -> egui::Pos2 {
    egui::pos2(
        rect.left() + point[0] * rect.width(),
        rect.top() + point[1] * rect.height(),
    )
}

fn line(
    painter: &egui::Painter,
    rect: egui::Rect,
    stroke: egui::Stroke,
    from: [f32; 2],
    to: [f32; 2],
) {
    painter.line_segment([point(rect, from), point(rect, to)], stroke);
}

fn lines(painter: &egui::Painter, rect: egui::Rect, stroke: egui::Stroke, points: &[[f32; 2]]) {
    for segment in points.windows(2) {
        line(painter, rect, stroke, segment[0], segment[1]);
    }
}

pub fn chevron(
    painter: &egui::Painter,
    button_rect: egui::Rect,
    color: egui::Color32,
    points_right: bool,
) {
    let rect = egui::Rect::from_center_size(button_rect.center(), egui::vec2(16.0, 16.0));
    let stroke = egui::Stroke::new(1.4, color);
    let points = if points_right {
        [[0.38, 0.25], [0.62, 0.5], [0.38, 0.75]]
    } else {
        [[0.62, 0.25], [0.38, 0.5], [0.62, 0.75]]
    };
    lines(painter, rect, stroke, &points);
}
