use crate::i18n::Text;
use crate::scene::{Alignment, DistributionAxis};
use eframe::egui;

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceTab {
    #[default]
    Prepare,
    Preview,
    Print,
}

impl WorkspaceTab {
    pub const ALL: [Self; 3] = [Self::Prepare, Self::Preview, Self::Print];

    pub fn label(self) -> Text {
        match self {
            Self::Prepare => Text::WorkspacePrepare,
            Self::Preview => Text::WorkspacePreview,
            Self::Print => Text::WorkspacePrint,
        }
    }

    pub fn cycled(self, reverse: bool) -> Self {
        let index = Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0);
        let index = if reverse {
            index.checked_sub(1).unwrap_or(Self::ALL.len() - 1)
        } else {
            (index + 1) % Self::ALL.len()
        };
        Self::ALL[index]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Model,
    Layers,
}

impl ViewMode {
    pub fn select(&mut self, requested: Self, has_layers: bool) -> bool {
        if requested == Self::Layers && !has_layers {
            return false;
        }
        let changed = *self != requested;
        *self = requested;
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    OpenProject,
    SaveProject,
    SaveProjectAs,
    Undo,
    Redo,
    Duplicate,
    Delete,
    SelectAll,
    HideSelected,
    UnhideAll,
    Move,
    Rotate,
    Scale,
    DropOnPlate,
    AutoOrient,
    Rotate90(usize),
    FitToPlate,
    AutoArrange,
    Align(Alignment),
    Distribute(DistributionAxis),
    ArrayCopy,
    BatchMeshExport,
    SectionToggle,
    CutPreview,
    Pack3D,
    ImageLabel,
    OuterWrap,
    Hollow,
    Supports,
    ManualSupports,
    Slice,
    CycleSlicerBackend,
    Export,
    ResetView,
    FrameSelection,
    ViewFront,
    ViewRight,
    ViewTop,
    CyclePanel(bool),
    OpenPalette,
    ShowShortcuts,
    Exit,
}

impl Command {
    pub const INVENTORY: &'static [Self] = &[
        Self::Open,
        Self::OpenProject,
        Self::SaveProject,
        Self::SaveProjectAs,
        Self::Undo,
        Self::Redo,
        Self::Duplicate,
        Self::Delete,
        Self::SelectAll,
        Self::HideSelected,
        Self::UnhideAll,
        Self::Move,
        Self::Rotate,
        Self::Scale,
        Self::DropOnPlate,
        Self::AutoOrient,
        Self::Rotate90(0),
        Self::Rotate90(1),
        Self::Rotate90(2),
        Self::FitToPlate,
        Self::AutoArrange,
        Self::Align(Alignment::Left),
        Self::Align(Alignment::Right),
        Self::Align(Alignment::Front),
        Self::Align(Alignment::Back),
        Self::Align(Alignment::Center),
        Self::Align(Alignment::Bottom),
        Self::Distribute(DistributionAxis::X),
        Self::Distribute(DistributionAxis::Y),
        Self::ArrayCopy,
        Self::BatchMeshExport,
        Self::SectionToggle,
        Self::CutPreview,
        Self::Pack3D,
        Self::ImageLabel,
        Self::OuterWrap,
        Self::Hollow,
        Self::Supports,
        Self::ManualSupports,
        Self::Slice,
        Self::CycleSlicerBackend,
        Self::Export,
        Self::ResetView,
        Self::FrameSelection,
        Self::ViewFront,
        Self::ViewRight,
        Self::ViewTop,
        Self::CyclePanel(false),
        Self::OpenPalette,
        Self::ShowShortcuts,
        Self::Exit,
    ];

    pub fn label(self) -> Text {
        match self {
            Self::Open => Text::OpenModel,
            Self::OpenProject => Text::OpenProject,
            Self::SaveProject => Text::SaveProject,
            Self::SaveProjectAs => Text::SaveProjectAs,
            Self::Undo => Text::Undo,
            Self::Redo => Text::Redo,
            Self::Duplicate => Text::Duplicate,
            Self::Delete => Text::Delete,
            Self::SelectAll => Text::SelectAll,
            Self::HideSelected => Text::HideSelected,
            Self::UnhideAll => Text::UnhideAll,
            Self::Move => Text::Move,
            Self::Rotate => Text::Rotate,
            Self::Scale => Text::Scale,
            Self::DropOnPlate => Text::DropOnPlate,
            Self::AutoOrient => Text::BestOrientation,
            Self::Rotate90(_) => Text::Rotate90,
            Self::FitToPlate => Text::FitToPlate,
            Self::AutoArrange => Text::AutoArrange,
            Self::Align(Alignment::Left) => Text::AlignLeft,
            Self::Align(Alignment::Right) => Text::AlignRight,
            Self::Align(Alignment::Front) => Text::AlignFront,
            Self::Align(Alignment::Back) => Text::AlignBack,
            Self::Align(Alignment::Center) => Text::AlignCenter,
            Self::Align(Alignment::Bottom) => Text::AlignBottom,
            Self::Distribute(DistributionAxis::X) => Text::DistributeX,
            Self::Distribute(DistributionAxis::Y) => Text::DistributeY,
            Self::ArrayCopy => Text::ArrayCopy,
            Self::BatchMeshExport => Text::ExportAllMeshes,
            Self::SectionToggle => Text::Section,
            Self::CutPreview => Text::CutPreview,
            Self::Pack3D => Text::Pack3D,
            Self::ImageLabel => Text::ImageLabel,
            Self::OuterWrap => Text::OuterWrap,
            Self::Hollow => Text::Hollow,
            Self::Supports => Text::Supports,
            Self::ManualSupports => Text::ManualSupports,
            Self::Slice => Text::Slice,
            Self::CycleSlicerBackend => Text::SlicerBackend,
            Self::Export => Text::Export,
            Self::ResetView => Text::ResetView,
            Self::FrameSelection => Text::FrameSelection,
            Self::ViewFront => Text::ViewFront,
            Self::ViewRight => Text::ViewRight,
            Self::ViewTop => Text::ViewTop,
            Self::CyclePanel(_) => Text::NextToolPanel,
            Self::OpenPalette => Text::CommandPalette,
            Self::ShowShortcuts => Text::ShortcutMap,
            Self::Exit => Text::Exit,
        }
    }

    pub fn hint(self) -> Text {
        match self {
            Self::Open => Text::OpenModelHint,
            Self::OpenProject => Text::OpenProjectHint,
            Self::SaveProject | Self::SaveProjectAs => Text::SaveProjectHint,
            Self::Undo => Text::UndoHint,
            Self::Redo => Text::RedoHint,
            Self::Duplicate => Text::DuplicateHint,
            Self::Delete => Text::DeleteHint,
            Self::SelectAll => Text::SelectAllHint,
            Self::HideSelected => Text::HideSelectedHint,
            Self::UnhideAll => Text::UnhideAllHint,
            Self::Move => Text::MoveToolHint,
            Self::Rotate => Text::RotateToolHint,
            Self::Scale => Text::ScaleToolHint,
            Self::DropOnPlate => Text::DropOnPlateHint,
            Self::AutoOrient => Text::BestOrientationHint,
            Self::Rotate90(_) => Text::Rotate90Hint,
            Self::FitToPlate => Text::FitToPlateHint,
            Self::AutoArrange => Text::AutoArrangeHint,
            Self::Align(_) => Text::Align,
            Self::Distribute(DistributionAxis::X) => Text::DistributeX,
            Self::Distribute(DistributionAxis::Y) => Text::DistributeY,
            Self::ArrayCopy => Text::ArrayCopy,
            Self::BatchMeshExport => Text::ExportAllMeshes,
            Self::SectionToggle => Text::Section,
            Self::CutPreview => Text::CutPreview,
            Self::Pack3D => Text::Pack3DHint,
            Self::ImageLabel => Text::ImageLabelHint,
            Self::OuterWrap => Text::OuterWrapHint,
            Self::Hollow => Text::HollowHint,
            Self::Supports => Text::SupportsHint,
            Self::ManualSupports => Text::ManualSupportsHint,
            Self::Slice => Text::SliceHint,
            Self::CycleSlicerBackend => Text::SlicerBackendHint,
            Self::Export => Text::ExportHint,
            Self::ResetView => Text::ResetViewHint,
            Self::FrameSelection => Text::FrameSelectionHint,
            Self::ViewFront | Self::ViewRight | Self::ViewTop => Text::ViewDirectionHint,
            Self::CyclePanel(_) => Text::NextToolPanelHint,
            Self::OpenPalette => Text::CommandPaletteHint,
            Self::ShowShortcuts => Text::ShortcutMapHint,
            Self::Exit => Text::Exit,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::OpenProject => "open_project",
            Self::SaveProject => "save_project",
            Self::SaveProjectAs => "save_project_as",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Duplicate => "duplicate",
            Self::Delete => "delete",
            Self::SelectAll => "select_all",
            Self::HideSelected => "hide_selected",
            Self::UnhideAll => "unhide_all",
            Self::Move => "move",
            Self::Rotate => "rotate",
            Self::Scale => "scale",
            Self::DropOnPlate => "drop_on_plate",
            Self::AutoOrient => "auto_orient",
            Self::Rotate90(0) => "rotate_90_x",
            Self::Rotate90(1) => "rotate_90_y",
            Self::Rotate90(_) => "rotate_90_z",
            Self::FitToPlate => "fit_to_plate",
            Self::AutoArrange => "auto_arrange",
            Self::Align(Alignment::Left) => "align_left",
            Self::Align(Alignment::Right) => "align_right",
            Self::Align(Alignment::Front) => "align_front",
            Self::Align(Alignment::Back) => "align_back",
            Self::Align(Alignment::Center) => "align_center",
            Self::Align(Alignment::Bottom) => "align_bottom",
            Self::Distribute(DistributionAxis::X) => "distribute_x",
            Self::Distribute(DistributionAxis::Y) => "distribute_y",
            Self::ArrayCopy => "array_copy",
            Self::BatchMeshExport => "batch_mesh_export",
            Self::SectionToggle => "section_toggle",
            Self::CutPreview => "cut_preview",
            Self::Pack3D => "pack_3d",
            Self::ImageLabel => "image_label",
            Self::OuterWrap => "outer_wrap",
            Self::Hollow => "hollow",
            Self::Supports => "supports",
            Self::ManualSupports => "manual_supports",
            Self::Slice => "slice",
            Self::CycleSlicerBackend => "cycle_slicer_backend",
            Self::Export => "export",
            Self::ResetView => "reset_view",
            Self::FrameSelection => "frame_selection",
            Self::ViewFront => "view_front",
            Self::ViewRight => "view_right",
            Self::ViewTop => "view_top",
            Self::CyclePanel(false) => "next_panel",
            Self::CyclePanel(true) => "previous_panel",
            Self::OpenPalette => "open_palette",
            Self::ShowShortcuts => "show_shortcuts",
            Self::Exit => "exit",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Open => "Ctrl+Shift+O",
            Self::OpenProject => "Ctrl+O",
            Self::SaveProject => "Ctrl+S",
            Self::SaveProjectAs => "Ctrl+Shift+S",
            Self::Undo => "Ctrl+Z",
            Self::Redo => "Ctrl+Shift+Z / Ctrl+Y",
            Self::Duplicate => "Ctrl+D",
            Self::Delete => "X / Delete",
            Self::SelectAll => "A",
            Self::HideSelected => "H",
            Self::UnhideAll => "Alt+H",
            Self::Move => "G",
            Self::Rotate => "R",
            Self::Scale => "S",
            Self::DropOnPlate => "B",
            Self::AutoOrient
            | Self::Rotate90(_)
            | Self::FitToPlate
            | Self::Align(_)
            | Self::Distribute(_)
            | Self::ArrayCopy
            | Self::BatchMeshExport => "",
            Self::SectionToggle => "C",
            Self::CutPreview => "",
            Self::Pack3D | Self::ImageLabel | Self::OuterWrap => "",
            Self::AutoArrange => "Shift+A",
            Self::Hollow => "Ctrl+H",
            Self::Supports => "T",
            Self::ManualSupports => "P",
            Self::Slice => "Ctrl+Enter",
            Self::CycleSlicerBackend => "—",
            Self::Export => "Ctrl+E",
            Self::ResetView => "Home",
            Self::FrameSelection => "F",
            Self::ViewFront => "1 / Numpad 1",
            Self::ViewRight => "3 / Numpad 3",
            Self::ViewTop => "7 / Numpad 7",
            Self::CyclePanel(_) => "Tab / Shift+Tab",
            Self::OpenPalette => "Ctrl+Space",
            Self::ShowShortcuts => "?",
            Self::Exit => "Ctrl+Q",
        }
    }

    pub fn shortcut_display(self) -> &'static str {
        let shortcut = self.shortcut();
        if shortcut.is_empty() {
            "—"
        } else {
            shortcut
        }
    }
}

pub fn palette_query_matches(query: &str, label: &str, hint: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || label.to_lowercase().contains(&query)
        || hint.to_lowercase().contains(&query)
}

pub fn palette_selection(selected: usize, command_count: usize, reverse: bool) -> usize {
    if command_count == 0 {
        return 0;
    }
    if reverse {
        selected.checked_sub(1).unwrap_or(command_count - 1)
    } else {
        (selected + 1) % command_count
    }
}

pub fn command_for_key(
    key: egui::Key,
    mut modifiers: egui::Modifiers,
    keyboard_free: bool,
    workspace: WorkspaceTab,
) -> Option<Command> {
    modifiers.command = false;
    let shift = egui::Modifiers::SHIFT;
    let alt = egui::Modifiers::ALT;
    let ctrl_shift = egui::Modifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };
    let modified = match (key, modifiers) {
        (egui::Key::Space, egui::Modifiers::CTRL) => Some(Command::OpenPalette),
        (egui::Key::Z, m) if m == ctrl_shift => Some(Command::Redo),
        (egui::Key::Y, egui::Modifiers::CTRL) => Some(Command::Redo),
        (egui::Key::Z, egui::Modifiers::CTRL) => Some(Command::Undo),
        (egui::Key::O, m) if m == ctrl_shift => Some(Command::Open),
        (egui::Key::O, egui::Modifiers::CTRL) => Some(Command::OpenProject),
        (egui::Key::S, m) if m == ctrl_shift => Some(Command::SaveProjectAs),
        (egui::Key::S, egui::Modifiers::CTRL) => Some(Command::SaveProject),
        (egui::Key::D, egui::Modifiers::CTRL) => Some(Command::Duplicate),
        (egui::Key::E, egui::Modifiers::CTRL) => Some(Command::Export),
        (egui::Key::Enter, egui::Modifiers::CTRL) => Some(Command::Slice),
        (egui::Key::Q, egui::Modifiers::CTRL) => Some(Command::Exit),
        (egui::Key::H, egui::Modifiers::CTRL) => Some(Command::Hollow),
        _ => None,
    };
    if modified.is_some() || !keyboard_free {
        return modified;
    }
    match (key, modifiers) {
        (egui::Key::Slash, m) if m == shift => Some(Command::ShowShortcuts),
        (egui::Key::Questionmark, m) if m == shift || m == egui::Modifiers::NONE => {
            Some(Command::ShowShortcuts)
        }
        (egui::Key::Delete | egui::Key::X, egui::Modifiers::NONE) => Some(Command::Delete),
        (egui::Key::Home, egui::Modifiers::NONE) => Some(Command::ResetView),
        (egui::Key::C, egui::Modifiers::NONE) => Some(Command::SectionToggle),
        (egui::Key::G, egui::Modifiers::NONE) => Some(Command::Move),
        (egui::Key::R, egui::Modifiers::NONE) => Some(Command::Rotate),
        (egui::Key::S, egui::Modifiers::NONE) => Some(Command::Scale),
        (egui::Key::B, egui::Modifiers::NONE) if workspace != WorkspaceTab::Preview => {
            Some(Command::DropOnPlate)
        }
        (egui::Key::A, egui::Modifiers::NONE) => Some(Command::SelectAll),
        (egui::Key::A, m) if m == shift => Some(Command::AutoArrange),
        (egui::Key::H, egui::Modifiers::NONE) => Some(Command::HideSelected),
        (egui::Key::H, m) if m == alt => Some(Command::UnhideAll),
        (egui::Key::T, egui::Modifiers::NONE) => Some(Command::Supports),
        (egui::Key::P, egui::Modifiers::NONE) => Some(Command::ManualSupports),
        (egui::Key::F, egui::Modifiers::NONE) => Some(Command::FrameSelection),
        (egui::Key::Num1, egui::Modifiers::NONE) => Some(Command::ViewFront),
        (egui::Key::Num3, egui::Modifiers::NONE) => Some(Command::ViewRight),
        (egui::Key::Num7, egui::Modifiers::NONE) => Some(Command::ViewTop),
        (egui::Key::Tab, egui::Modifiers::NONE) => Some(Command::CyclePanel(false)),
        (egui::Key::Tab, m) if m == shift => Some(Command::CyclePanel(true)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarTool {
    Open,
    Undo,
    Redo,
    Move,
    Rotate,
    Scale,
    DropOnPlate,
    AutoOrient,
    Rotate90,
    FitToPlate,
    AutoArrange,
    Hollow,
    Supports,
    ManualSupports,
    Slice,
    Export,
}

impl ToolbarTool {
    pub fn command(self) -> Command {
        match self {
            Self::Open => Command::Open,
            Self::Undo => Command::Undo,
            Self::Redo => Command::Redo,
            Self::Move => Command::Move,
            Self::Rotate => Command::Rotate,
            Self::Scale => Command::Scale,
            Self::DropOnPlate => Command::DropOnPlate,
            Self::AutoOrient => Command::AutoOrient,
            Self::Rotate90 => Command::Rotate90(2),
            Self::FitToPlate => Command::FitToPlate,
            Self::AutoArrange => Command::AutoArrange,
            Self::Hollow => Command::Hollow,
            Self::Supports => Command::Supports,
            Self::ManualSupports => Command::ManualSupports,
            Self::Slice => Command::Slice,
            Self::Export => Command::Export,
        }
    }

    pub fn label(self) -> Text {
        self.command().label()
    }

    pub fn hint(self) -> Text {
        self.command().hint()
    }

    pub fn shortcut(self) -> &'static str {
        self.command().shortcut()
    }
}

pub fn tool_is_visible(tool: ToolbarTool, tab: WorkspaceTab) -> bool {
    match tab {
        WorkspaceTab::Prepare => true,
        WorkspaceTab::Preview => !matches!(
            tool,
            ToolbarTool::Hollow | ToolbarTool::Supports | ToolbarTool::ManualSupports
        ),
        WorkspaceTab::Print => matches!(tool, ToolbarTool::Open | ToolbarTool::Export),
    }
}

const FILE_TOOLS: &[ToolbarTool] = &[ToolbarTool::Open];
const HISTORY_TOOLS: &[ToolbarTool] = &[ToolbarTool::Undo, ToolbarTool::Redo];
const MESH_TOOLS: &[ToolbarTool] = &[
    ToolbarTool::Hollow,
    ToolbarTool::Supports,
    ToolbarTool::ManualSupports,
];
const OUTPUT_TOOLS: &[ToolbarTool] = &[ToolbarTool::Slice, ToolbarTool::Export];

pub const TOOLBAR_GROUPS: [&[ToolbarTool]; 4] =
    [FILE_TOOLS, HISTORY_TOOLS, MESH_TOOLS, OUTPUT_TOOLS];
pub const TOOLBAR_GROUP_SIZES: [usize; 4] = [1, 2, 3, 2];
pub const VIEWPORT_TOOLS: [ToolbarTool; 8] = [
    ToolbarTool::Move,
    ToolbarTool::Rotate,
    ToolbarTool::Scale,
    ToolbarTool::DropOnPlate,
    ToolbarTool::AutoOrient,
    ToolbarTool::Rotate90,
    ToolbarTool::FitToPlate,
    ToolbarTool::AutoArrange,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn every_toolbar_icon_has_a_localized_tooltip() {
        for tool in TOOLBAR_GROUPS
            .into_iter()
            .flatten()
            .chain(VIEWPORT_TOOLS.iter())
        {
            for language in [Language::Russian, Language::English] {
                assert!(!tool.label().get(language).is_empty());
                assert!(!tool.hint().get(language).is_empty());
            }
        }
    }

    #[test]
    fn command_inventory_has_complete_localized_metadata() {
        assert!(Command::INVENTORY.contains(&Command::Open));
        assert!(Command::INVENTORY.contains(&Command::Export));
        for command in Command::INVENTORY {
            for language in [Language::Russian, Language::English] {
                assert!(!command.label().get(language).is_empty());
                assert!(!command.hint().get(language).is_empty());
                assert!(!command.shortcut_display().is_empty());
            }
        }
    }

    #[test]
    fn tool_row_is_context_sensitive_without_losing_commands() {
        for tool in TOOLBAR_GROUPS.into_iter().flatten().copied() {
            assert!(tool_is_visible(tool, WorkspaceTab::Prepare));
            assert_eq!(
                tool_is_visible(tool, WorkspaceTab::Print),
                matches!(tool, ToolbarTool::Open | ToolbarTool::Export)
            );
        }
        assert!(!tool_is_visible(ToolbarTool::Hollow, WorkspaceTab::Preview));
        assert!(tool_is_visible(ToolbarTool::Slice, WorkspaceTab::Preview));
    }

    #[test]
    fn workspace_tabs_use_the_owner_workflow_order() {
        assert_eq!(
            WorkspaceTab::ALL.map(|tab| tab.label().get(Language::English)),
            ["Prepare", "Preview", "Print"]
        );
        assert_eq!(
            WorkspaceTab::ALL.map(|tab| tab.label().get(Language::Russian)),
            ["Подготовка", "Предпросмотр", "Печать"]
        );
    }

    #[test]
    fn view_mode_switch_allows_layers_only_after_slicing() {
        let mut mode = ViewMode::Model;
        assert!(!mode.select(ViewMode::Layers, false));
        assert_eq!(mode, ViewMode::Model);
        assert!(mode.select(ViewMode::Layers, true));
        assert_eq!(mode, ViewMode::Layers);
        assert!(mode.select(ViewMode::Model, true));
        assert_eq!(mode, ViewMode::Model);
    }

    #[test]
    fn blender_hotkeys_route_without_legacy_conflicts() {
        let none = egui::Modifiers::NONE;
        for (key, modifiers, expected) in [
            (egui::Key::G, none, Command::Move),
            (egui::Key::R, none, Command::Rotate),
            (egui::Key::S, none, Command::Scale),
            (egui::Key::X, none, Command::Delete),
            (egui::Key::Delete, none, Command::Delete),
            (egui::Key::H, none, Command::HideSelected),
            (egui::Key::H, egui::Modifiers::ALT, Command::UnhideAll),
            (egui::Key::A, none, Command::SelectAll),
            (egui::Key::A, egui::Modifiers::SHIFT, Command::AutoArrange),
            (egui::Key::H, egui::Modifiers::CTRL, Command::Hollow),
            (egui::Key::F, none, Command::FrameSelection),
            (egui::Key::Num1, none, Command::ViewFront),
            (egui::Key::Num3, none, Command::ViewRight),
            (egui::Key::Num7, none, Command::ViewTop),
            (egui::Key::Tab, none, Command::CyclePanel(false)),
            (
                egui::Key::Tab,
                egui::Modifiers::SHIFT,
                Command::CyclePanel(true),
            ),
        ] {
            assert_eq!(
                command_for_key(key, modifiers, true, WorkspaceTab::Prepare),
                Some(expected),
                "{key:?} {modifiers:?}"
            );
        }
        assert_eq!(Command::Move.shortcut(), "G");
        assert_eq!(Command::FitToPlate.shortcut(), "");
        assert_eq!(Command::FrameSelection.shortcut(), "F");
    }

    #[test]
    fn native_linux_ctrl_and_questionmark_events_route_correctly() {
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let ctrl_shift = egui::Modifiers {
            ctrl: true,
            shift: true,
            command: true,
            ..Default::default()
        };
        for (key, modifiers, expected) in [
            (egui::Key::Space, ctrl, Command::OpenPalette),
            (egui::Key::S, ctrl, Command::SaveProject),
            (egui::Key::S, ctrl_shift, Command::SaveProjectAs),
            (egui::Key::Z, ctrl, Command::Undo),
            (egui::Key::Z, ctrl_shift, Command::Redo),
            (egui::Key::H, ctrl, Command::Hollow),
        ] {
            assert_eq!(
                command_for_key(key, modifiers, true, WorkspaceTab::Prepare),
                Some(expected),
                "{key:?} {modifiers:?}"
            );
        }
        assert_eq!(
            command_for_key(
                egui::Key::Questionmark,
                egui::Modifiers::SHIFT,
                true,
                WorkspaceTab::Prepare
            ),
            Some(Command::ShowShortcuts)
        );
    }

    #[test]
    fn text_focus_blocks_single_keys_but_keeps_global_shortcuts() {
        for key in [
            egui::Key::G,
            egui::Key::H,
            egui::Key::A,
            egui::Key::F,
            egui::Key::Num1,
            egui::Key::Tab,
            egui::Key::X,
        ] {
            assert_eq!(
                command_for_key(key, egui::Modifiers::NONE, false, WorkspaceTab::Prepare),
                None,
                "{key:?} must not fire while editing text"
            );
        }
        assert_eq!(
            command_for_key(
                egui::Key::S,
                egui::Modifiers::CTRL,
                false,
                WorkspaceTab::Prepare
            ),
            Some(Command::SaveProject)
        );
        assert_eq!(
            command_for_key(
                egui::Key::Space,
                egui::Modifiers::CTRL,
                false,
                WorkspaceTab::Prepare
            ),
            Some(Command::OpenPalette)
        );
    }

    #[test]
    fn palette_search_uses_displayed_labels_and_hints() {
        assert!(palette_query_matches("", "Открыть проект", "Загрузить"));
        assert!(palette_query_matches(
            " z ",
            "Вращение Z +90°",
            "Повернуть выбранное"
        ));
        assert!(palette_query_matches(
            "ЗАГРУЗИТЬ",
            "Открыть проект",
            "Загрузить сцену"
        ));
        assert!(!palette_query_matches(
            "печать",
            "Открыть проект",
            "Загрузить сцену"
        ));
    }

    #[test]
    fn palette_arrow_selection_wraps_and_handles_empty_results() {
        assert_eq!(palette_selection(0, 0, false), 0);
        assert_eq!(palette_selection(0, 3, false), 1);
        assert_eq!(palette_selection(2, 3, false), 0);
        assert_eq!(palette_selection(0, 3, true), 2);
        assert_eq!(palette_selection(2, 3, true), 1);
    }

    #[test]
    fn tab_cycles_workspaces_in_both_directions() {
        assert_eq!(WorkspaceTab::Prepare.cycled(false), WorkspaceTab::Preview);
        assert_eq!(WorkspaceTab::Preview.cycled(false), WorkspaceTab::Print);
        assert_eq!(WorkspaceTab::Print.cycled(false), WorkspaceTab::Prepare);
        assert_eq!(WorkspaceTab::Prepare.cycled(true), WorkspaceTab::Print);
        assert_eq!(WorkspaceTab::Print.cycled(true), WorkspaceTab::Preview);
    }
}
