use crate::theme;
use eframe::egui;
use std::collections::BTreeMap;

pub const MENU_HEIGHT: f32 = 40.0;
pub const TOOLBAR_HEIGHT: f32 = 44.0;
pub const STATUS_HEIGHT: f32 = 24.0;
pub const MODELS_PANEL_WIDTH: f32 = 240.0;
pub const RIGHT_PANEL_WIDTH: f32 = 320.0;
pub const COLLAPSED_PANEL_WIDTH: f32 = 36.0;
pub const TOOL_BUTTON_SIZE: egui::Vec2 = egui::Vec2::new(36.0, 32.0);
pub const TOOLBAR_GROUP_COUNT: usize = 4;

const TOOL_SPACING: f32 = 2.0;
const GROUP_SEPARATOR_WIDTH: f32 = 11.0;
const OVERFLOW_BUTTON_WIDTH: f32 = 32.0;
const TOOLBAR_HORIZONTAL_MARGIN: f32 = 16.0;

pub fn menu_bar() -> egui::Panel {
    egui::Panel::top("menu-bar")
        .exact_size(MENU_HEIGHT)
        .frame(bar_frame(3))
}

pub fn toolbar() -> egui::Panel {
    egui::Panel::top("fixed-toolbar")
        .exact_size(TOOLBAR_HEIGHT)
        .frame(bar_frame(4))
}

pub fn models<R>(
    ui: &mut egui::Ui,
    expanded: &mut bool,
    add_contents: impl FnOnce(&mut egui::Ui, bool) -> R,
) -> egui::InnerResponse<R> {
    let panel_frame = egui::Frame::NONE
        .fill(theme::PANEL)
        .inner_margin(egui::Margin::same(8));
    let collapsed = egui::Panel::left("models-panel-collapsed")
        .resizable(true)
        .exact_size(COLLAPSED_PANEL_WIDTH)
        .max_size(COLLAPSED_PANEL_WIDTH + 8.0)
        .frame(panel_frame);
    let expanded_panel = egui::Panel::left("models-panel")
        .resizable(true)
        .default_size(MODELS_PANEL_WIDTH)
        .size_range(180.0..=340.0)
        .frame(panel_frame);
    egui::Panel::show_switched(ui, expanded, collapsed, expanded_panel, add_contents)
}

pub fn status_bar() -> egui::Panel {
    egui::Panel::bottom("status-bar")
        .exact_size(STATUS_HEIGHT)
        .frame(bar_frame(2))
}

fn bar_frame(vertical_margin: i8) -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::PANEL)
        .inner_margin(egui::Margin::symmetric(8, vertical_margin))
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct EditorPanels {
    pub right_open: bool,
    pub models_open: bool,
    pub advanced_open: bool,
    pub exact_values_open: bool,
    pub sections: BTreeMap<String, bool>,
}

impl Default for EditorPanels {
    fn default() -> Self {
        Self {
            right_open: true,
            models_open: true,
            advanced_open: false,
            exact_values_open: false,
            sections: BTreeMap::new(),
        }
    }
}

impl EditorPanels {
    pub fn toggle_advanced(&mut self) {
        self.advanced_open = !self.advanced_open;
        if !self.advanced_open {
            self.exact_values_open = false;
        }
    }

    pub fn toggle_exact_values(&mut self) {
        self.exact_values_open = !self.exact_values_open;
    }
}

pub fn controls<R>(
    ui: &mut egui::Ui,
    expanded: &mut bool,
    add_contents: impl FnOnce(&mut egui::Ui, bool) -> R,
) -> egui::InnerResponse<R> {
    let panel_frame = egui::Frame::NONE
        .fill(theme::PANEL)
        .inner_margin(egui::Margin::same(8));
    let collapsed = egui::Panel::right("controls-collapsed")
        .resizable(true)
        .exact_size(COLLAPSED_PANEL_WIDTH)
        .max_size(COLLAPSED_PANEL_WIDTH + 8.0)
        .frame(panel_frame);
    let expanded_panel = egui::Panel::right("controls")
        .resizable(true)
        .default_size(RIGHT_PANEL_WIDTH)
        .size_range(280.0..=480.0)
        .frame(panel_frame);
    egui::Panel::show_switched(ui, expanded, collapsed, expanded_panel, add_contents)
}

fn section_state_id() -> egui::Id {
    egui::Id::unique("editor-section-states")
}

pub fn restore_sections(ctx: &egui::Context, sections: &BTreeMap<String, bool>) {
    ctx.data_mut(|data| data.insert_temp(section_state_id(), sections.clone()));
}

pub fn saved_sections(ctx: &egui::Context) -> BTreeMap<String, bool> {
    ctx.data(|data| data.get_temp(section_state_id()))
        .unwrap_or_default()
}

pub fn section<R>(
    ui: &mut egui::Ui,
    id: &'static str,
    title: impl Into<egui::WidgetText>,
    default_open: bool,
    open: Option<bool>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::CollapsingResponse<R> {
    let persisted_open = open.is_none().then(|| {
        saved_sections(ui.ctx())
            .get(id)
            .copied()
            .unwrap_or(default_open)
    });
    let effective_open = open.or(persisted_open);
    let response = egui::Frame::NONE
        .fill(theme::FIELD)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            egui::CollapsingHeader::new(title)
                .id_salt(id)
                .default_open(default_open)
                .open(effective_open)
                .show_background(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    add_contents(ui)
                })
        })
        .inner;
    if let Some(was_open) = persisted_open {
        if response.header_response.clicked() {
            ui.ctx().data_mut(|data| {
                data.get_temp_mut_or_insert_with::<BTreeMap<String, bool>>(
                    section_state_id(),
                    BTreeMap::new,
                )
                .insert(id.to_owned(), !was_open);
            });
        }
    }
    response
}

pub fn property_grid<R>(
    ui: &mut egui::Ui,
    id: &'static str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, add_contents)
}

pub fn property_value(ui: &mut egui::Ui, widget: impl egui::Widget) -> egui::Response {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(widget)
    })
    .inner
}

pub fn property_cell<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Center),
        add_contents,
    )
}

pub fn visible_toolbar_groups(
    available_width: f32,
    group_sizes: [usize; TOOLBAR_GROUP_COUNT],
) -> [bool; TOOLBAR_GROUP_COUNT] {
    let full_width = groups_width(group_sizes, [true; TOOLBAR_GROUP_COUNT]);
    if available_width >= full_width {
        return [true; TOOLBAR_GROUP_COUNT];
    }

    let mut visible = [false; TOOLBAR_GROUP_COUNT];
    let budget = available_width - OVERFLOW_BUTTON_WIDTH;
    for index in 0..TOOLBAR_GROUP_COUNT {
        let mut candidate = visible;
        candidate[index] = true;
        if groups_width(group_sizes, candidate) <= budget {
            visible = candidate;
        } else {
            break;
        }
    }
    visible
}

fn groups_width(
    group_sizes: [usize; TOOLBAR_GROUP_COUNT],
    visible: [bool; TOOLBAR_GROUP_COUNT],
) -> f32 {
    let visible_count = visible.iter().filter(|visible| **visible).count();
    let buttons = group_sizes
        .iter()
        .zip(visible)
        .filter_map(|(size, visible)| visible.then_some(*size))
        .sum::<usize>();
    let spacers = buttons.saturating_sub(visible_count);
    let separators = visible_count.saturating_sub(1);
    TOOLBAR_HORIZONTAL_MARGIN
        + buttons as f32 * TOOL_BUTTON_SIZE.x
        + spacers as f32 * TOOL_SPACING
        + separators as f32 * GROUP_SEPARATOR_WIDTH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_fits_at_1280_and_uses_overflow_when_narrow() {
        let groups = [1, 2, 3, 2];
        assert_eq!(
            visible_toolbar_groups(1280.0, groups),
            [true; TOOLBAR_GROUP_COUNT]
        );
        let narrow = visible_toolbar_groups(240.0, groups);
        assert!(narrow.iter().any(|visible| !visible));
        let width = groups_width(groups, narrow) + OVERFLOW_BUTTON_WIDTH;
        assert!(width <= 240.0, "toolbar width {width} exceeds 240");
    }

    #[test]
    fn advanced_and_exact_sections_start_closed_and_close_together() {
        let mut panels = EditorPanels::default();
        assert!(panels.right_open);
        assert!(panels.models_open);
        assert!(!panels.advanced_open);
        assert!(!panels.exact_values_open);
        panels.toggle_advanced();
        panels.toggle_exact_values();
        assert!(panels.advanced_open && panels.exact_values_open);
        panels.toggle_advanced();
        assert!(!panels.advanced_open && !panels.exact_values_open);
    }

    #[test]
    fn every_section_state_survives_a_ui_context_round_trip() {
        let ctx = egui::Context::default();
        let sections = [
            ("prepare-print-settings-section".to_owned(), true),
            ("transform-section".to_owned(), false),
            ("supports-section".to_owned(), true),
            ("viewport-settings-section".to_owned(), false),
        ]
        .into_iter()
        .collect();
        restore_sections(&ctx, &sections);
        assert_eq!(saved_sections(&ctx), sections);
    }

    #[test]
    fn clicking_a_section_updates_its_persisted_state() {
        let ctx = egui::Context::default();
        let mut header_rect = egui::Rect::NOTHING;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            header_rect = section(ui, "click-test", "Settings", false, None, |_| {})
                .header_response
                .rect;
        });
        output.drop_without_applying_deltas();
        let position = header_rect.center();
        for pressed in [true, false] {
            let input = egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                section(ui, "click-test", "Settings", false, None, |_| {});
            });
            output.drop_without_applying_deltas();
        }
        assert_eq!(saved_sections(&ctx).get("click-test"), Some(&true));
    }

    #[test]
    fn models_panel_supports_expanded_and_collapsed_states() {
        for expanded in [false, true] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let mut state = expanded;
                models(ui, &mut state, |ui, shown| {
                    assert_eq!(shown, expanded);
                    ui.label("Models");
                });
            });
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn shell_layout_does_not_panic_at_target_and_small_sizes() {
        for size in [
            egui::vec2(1280.0, 800.0),
            egui::vec2(1920.0, 1080.0),
            egui::vec2(640.0, 480.0),
        ] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                menu_bar().show(ui, |ui| {
                    egui::MenuBar::new().ui(ui, |ui| {
                        ui.menu_button("Файл", |ui| {
                            ui.label("Открыть");
                        });
                        ui.menu_button("Правка", |_| {});
                        ui.menu_button("Вид", |_| {});
                        ui.menu_button("Принтер", |_| {});
                        ui.menu_button("Справка", |_| {});
                        let _ = ui.button("Prepare");
                        let _ = ui.button("Preview");
                        let _ = ui.button("Print");
                    });
                });
                toolbar().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let _ = ui.button("Platform 1");
                        for _ in 0..13 {
                            ui.add(egui::Button::new("+").min_size(TOOL_BUTTON_SIZE));
                        }
                    });
                });
                status_bar().show(ui, |ui| {
                    ui.label("ЛКМ — модель, ПКМ — орбита, СКМ — сдвиг");
                });
                let mut expanded = true;
                models(ui, &mut expanded, |ui, expanded| {
                    if expanded {
                        ui.label("Models");
                    }
                });
                let mut expanded = true;
                controls(ui, &mut expanded, |ui, expanded| {
                    if expanded {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for index in 0..7 {
                                section(
                                    ui,
                                    "test-section",
                                    format!("Section {index}"),
                                    index == 0,
                                    None,
                                    |ui| {
                                        ui.label("Content");
                                    },
                                );
                            }
                        });
                    }
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.label("Viewport");
                });
            });
            output.drop_without_applying_deltas();
        }
    }
}
