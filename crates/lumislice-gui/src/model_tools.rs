use crate::i18n::{Language, Text};
use crate::mesh_io::BatchCollisionPolicy;
use crate::scene::{Alignment, ArrayOptions, DistributionAxis};
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModelToolsAction {
    Align(Alignment),
    Distribute(DistributionAxis),
    Array(ArrayOptions),
    BatchExport {
        format: &'static str,
        collision_policy: BatchCollisionPolicy,
    },
}

#[derive(Clone, Debug)]
pub struct ModelToolsState {
    pub array: ArrayOptions,
    pub batch_format: &'static str,
    pub collision_policy: BatchCollisionPolicy,
}

impl Default for ModelToolsState {
    fn default() -> Self {
        Self {
            array: ArrayOptions::default(),
            batch_format: "stl",
            collision_policy: BatchCollisionPolicy::Error,
        }
    }
}

impl ModelToolsState {
    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        selected_count: usize,
        models_available: bool,
        idle: bool,
    ) -> Vec<ModelToolsAction> {
        let text = |text| Text::get(text, language);
        let mut actions = Vec::new();
        ui.label(text(Text::Align));
        ui.horizontal_wrapped(|ui| {
            for (alignment, label) in [
                (Alignment::Left, Text::AlignLeft),
                (Alignment::Right, Text::AlignRight),
                (Alignment::Front, Text::AlignFront),
                (Alignment::Back, Text::AlignBack),
                (Alignment::Center, Text::AlignCenter),
                (Alignment::Bottom, Text::AlignBottom),
            ] {
                if ui
                    .add_enabled(idle && selected_count > 0, egui::Button::new(text(label)))
                    .clicked()
                {
                    actions.push(ModelToolsAction::Align(alignment));
                }
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    idle && selected_count >= 3,
                    egui::Button::new(text(Text::DistributeX)),
                )
                .clicked()
            {
                actions.push(ModelToolsAction::Distribute(DistributionAxis::X));
            }
            if ui
                .add_enabled(
                    idle && selected_count >= 3,
                    egui::Button::new(text(Text::DistributeY)),
                )
                .clicked()
            {
                actions.push(ModelToolsAction::Distribute(DistributionAxis::Y));
            }
        });
        ui.separator();
        ui.label(text(Text::ArrayCounts));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.array.count_x)
                    .range(1..=32)
                    .prefix("X "),
            );
            ui.add(
                egui::DragValue::new(&mut self.array.count_y)
                    .range(1..=32)
                    .prefix("Y "),
            );
        });
        if ui
            .add_enabled(
                idle && selected_count > 0,
                egui::Button::new(text(Text::ArrayCopy)),
            )
            .clicked()
        {
            actions.push(ModelToolsAction::Array(self.array));
        }
        ui.separator();
        ui.label(text(Text::MeshExportFormat));
        egui::ComboBox::from_id_salt("batch-mesh-format")
            .selected_text(self.batch_format.to_ascii_uppercase())
            .show_ui(ui, |ui| {
                for format in ["stl", "obj", "3mf"] {
                    ui.selectable_value(
                        &mut self.batch_format,
                        format,
                        format.to_ascii_uppercase(),
                    );
                }
            });
        egui::CollapsingHeader::new(text(Text::Advanced))
            .id_salt("model-tools-advanced")
            .show(ui, |ui| {
                ui.label(text(Text::ArrayGaps));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.array.gap_x_mm)
                            .range(0.0..=1000.0)
                            .speed(0.1)
                            .prefix("X "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.array.gap_y_mm)
                            .range(0.0..=1000.0)
                            .speed(0.1)
                            .prefix("Y "),
                    );
                });
                ui.label(text(Text::CollisionPolicy));
                egui::ComboBox::from_id_salt("batch-collision-policy")
                    .selected_text(text(match self.collision_policy {
                        BatchCollisionPolicy::Error => Text::CollisionError,
                        BatchCollisionPolicy::Overwrite => Text::CollisionOverwrite,
                        BatchCollisionPolicy::Rename => Text::CollisionRename,
                    }))
                    .show_ui(ui, |ui| {
                        for (policy, label) in [
                            (BatchCollisionPolicy::Error, Text::CollisionError),
                            (BatchCollisionPolicy::Rename, Text::CollisionRename),
                            (BatchCollisionPolicy::Overwrite, Text::CollisionOverwrite),
                        ] {
                            ui.selectable_value(&mut self.collision_policy, policy, text(label));
                        }
                    });
            });
        if ui
            .add_enabled(
                idle && models_available,
                egui::Button::new(text(Text::ExportAllMeshes)),
            )
            .clicked()
        {
            actions.push(ModelToolsAction::BatchExport {
                format: self.batch_format,
                collision_policy: self.collision_policy,
            });
        }
        actions
    }
}
