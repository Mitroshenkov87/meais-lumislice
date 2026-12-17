use crate::tools::{Command, WorkspaceTab};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShortcutKey {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Enter,
    Escape,
    Space,
    Tab,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Slash,
    Questionmark,
}

impl ShortcutKey {
    pub fn from_egui(key: egui::Key) -> Option<Self> {
        Some(match key {
            egui::Key::A => Self::A,
            egui::Key::B => Self::B,
            egui::Key::C => Self::C,
            egui::Key::D => Self::D,
            egui::Key::E => Self::E,
            egui::Key::F => Self::F,
            egui::Key::G => Self::G,
            egui::Key::H => Self::H,
            egui::Key::I => Self::I,
            egui::Key::J => Self::J,
            egui::Key::K => Self::K,
            egui::Key::L => Self::L,
            egui::Key::M => Self::M,
            egui::Key::N => Self::N,
            egui::Key::O => Self::O,
            egui::Key::P => Self::P,
            egui::Key::Q => Self::Q,
            egui::Key::R => Self::R,
            egui::Key::S => Self::S,
            egui::Key::T => Self::T,
            egui::Key::U => Self::U,
            egui::Key::V => Self::V,
            egui::Key::W => Self::W,
            egui::Key::X => Self::X,
            egui::Key::Y => Self::Y,
            egui::Key::Z => Self::Z,
            egui::Key::Num0 => Self::Num0,
            egui::Key::Num1 => Self::Num1,
            egui::Key::Num2 => Self::Num2,
            egui::Key::Num3 => Self::Num3,
            egui::Key::Num4 => Self::Num4,
            egui::Key::Num5 => Self::Num5,
            egui::Key::Num6 => Self::Num6,
            egui::Key::Num7 => Self::Num7,
            egui::Key::Num8 => Self::Num8,
            egui::Key::Num9 => Self::Num9,
            egui::Key::F1 => Self::F1,
            egui::Key::F2 => Self::F2,
            egui::Key::F3 => Self::F3,
            egui::Key::F4 => Self::F4,
            egui::Key::F5 => Self::F5,
            egui::Key::F6 => Self::F6,
            egui::Key::F7 => Self::F7,
            egui::Key::F8 => Self::F8,
            egui::Key::F9 => Self::F9,
            egui::Key::F10 => Self::F10,
            egui::Key::F11 => Self::F11,
            egui::Key::F12 => Self::F12,
            egui::Key::Enter => Self::Enter,
            egui::Key::Escape => Self::Escape,
            egui::Key::Space => Self::Space,
            egui::Key::Tab => Self::Tab,
            egui::Key::Backspace => Self::Backspace,
            egui::Key::Delete => Self::Delete,
            egui::Key::Insert => Self::Insert,
            egui::Key::Home => Self::Home,
            egui::Key::End => Self::End,
            egui::Key::PageUp => Self::PageUp,
            egui::Key::PageDown => Self::PageDown,
            egui::Key::ArrowUp => Self::ArrowUp,
            egui::Key::ArrowDown => Self::ArrowDown,
            egui::Key::ArrowLeft => Self::ArrowLeft,
            egui::Key::ArrowRight => Self::ArrowRight,
            egui::Key::Slash => Self::Slash,
            egui::Key::Questionmark => Self::Questionmark,
            _ => return None,
        })
    }

    pub fn to_egui(self) -> egui::Key {
        match self {
            Self::A => egui::Key::A,
            Self::B => egui::Key::B,
            Self::C => egui::Key::C,
            Self::D => egui::Key::D,
            Self::E => egui::Key::E,
            Self::F => egui::Key::F,
            Self::G => egui::Key::G,
            Self::H => egui::Key::H,
            Self::I => egui::Key::I,
            Self::J => egui::Key::J,
            Self::K => egui::Key::K,
            Self::L => egui::Key::L,
            Self::M => egui::Key::M,
            Self::N => egui::Key::N,
            Self::O => egui::Key::O,
            Self::P => egui::Key::P,
            Self::Q => egui::Key::Q,
            Self::R => egui::Key::R,
            Self::S => egui::Key::S,
            Self::T => egui::Key::T,
            Self::U => egui::Key::U,
            Self::V => egui::Key::V,
            Self::W => egui::Key::W,
            Self::X => egui::Key::X,
            Self::Y => egui::Key::Y,
            Self::Z => egui::Key::Z,
            Self::Num0 => egui::Key::Num0,
            Self::Num1 => egui::Key::Num1,
            Self::Num2 => egui::Key::Num2,
            Self::Num3 => egui::Key::Num3,
            Self::Num4 => egui::Key::Num4,
            Self::Num5 => egui::Key::Num5,
            Self::Num6 => egui::Key::Num6,
            Self::Num7 => egui::Key::Num7,
            Self::Num8 => egui::Key::Num8,
            Self::Num9 => egui::Key::Num9,
            Self::F1 => egui::Key::F1,
            Self::F2 => egui::Key::F2,
            Self::F3 => egui::Key::F3,
            Self::F4 => egui::Key::F4,
            Self::F5 => egui::Key::F5,
            Self::F6 => egui::Key::F6,
            Self::F7 => egui::Key::F7,
            Self::F8 => egui::Key::F8,
            Self::F9 => egui::Key::F9,
            Self::F10 => egui::Key::F10,
            Self::F11 => egui::Key::F11,
            Self::F12 => egui::Key::F12,
            Self::Enter => egui::Key::Enter,
            Self::Escape => egui::Key::Escape,
            Self::Space => egui::Key::Space,
            Self::Tab => egui::Key::Tab,
            Self::Backspace => egui::Key::Backspace,
            Self::Delete => egui::Key::Delete,
            Self::Insert => egui::Key::Insert,
            Self::Home => egui::Key::Home,
            Self::End => egui::Key::End,
            Self::PageUp => egui::Key::PageUp,
            Self::PageDown => egui::Key::PageDown,
            Self::ArrowUp => egui::Key::ArrowUp,
            Self::ArrowDown => egui::Key::ArrowDown,
            Self::ArrowLeft => egui::Key::ArrowLeft,
            Self::ArrowRight => egui::Key::ArrowRight,
            Self::Slash => egui::Key::Slash,
            Self::Questionmark => egui::Key::Questionmark,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Num0 => "0".into(),
            Self::Num1 => "1".into(),
            Self::Num2 => "2".into(),
            Self::Num3 => "3".into(),
            Self::Num4 => "4".into(),
            Self::Num5 => "5".into(),
            Self::Num6 => "6".into(),
            Self::Num7 => "7".into(),
            Self::Num8 => "8".into(),
            Self::Num9 => "9".into(),
            Self::ArrowUp => "Up".into(),
            Self::ArrowDown => "Down".into(),
            Self::ArrowLeft => "Left".into(),
            Self::ArrowRight => "Right".into(),
            Self::Questionmark => "?".into(),
            other => format!("{other:?}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(default)]
pub struct ShortcutModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub command: bool,
}

impl ShortcutModifiers {
    fn from_egui(modifiers: egui::Modifiers) -> Self {
        Self {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            command: modifiers.command,
        }
    }

    fn matches(self, modifiers: egui::Modifiers) -> bool {
        self == Self::from_egui(modifiers)
    }

    fn is_global(self) -> bool {
        self.ctrl || self.command
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyBinding {
    pub key: ShortcutKey,
    #[serde(default)]
    pub modifiers: ShortcutModifiers,
}

impl KeyBinding {
    const fn new(key: ShortcutKey, modifiers: ShortcutModifiers) -> Self {
        Self { key, modifiers }
    }

    pub fn from_input(key: egui::Key, modifiers: egui::Modifiers) -> Option<Self> {
        Some(Self {
            key: ShortcutKey::from_egui(key)?,
            modifiers: ShortcutModifiers::from_egui(modifiers),
        })
    }

    pub fn matches(self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        self.key.to_egui() == key && self.modifiers.matches(modifiers)
    }

    pub fn label(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl".into());
        }
        if self.modifiers.command && !self.modifiers.ctrl {
            parts.push("Cmd".into());
        }
        if self.modifiers.alt {
            parts.push("Alt".into());
        }
        if self.modifiers.shift {
            parts.push("Shift".into());
        }
        parts.push(self.key.label());
        parts.join("+")
    }
}

const NONE: ShortcutModifiers = ShortcutModifiers {
    ctrl: false,
    alt: false,
    shift: false,
    command: false,
};
const CTRL: ShortcutModifiers = ShortcutModifiers {
    ctrl: true,
    alt: false,
    shift: false,
    command: false,
};
const SHIFT: ShortcutModifiers = ShortcutModifiers {
    ctrl: false,
    alt: false,
    shift: true,
    command: false,
};
const ALT: ShortcutModifiers = ShortcutModifiers {
    ctrl: false,
    alt: true,
    shift: false,
    command: false,
};
const CTRL_SHIFT: ShortcutModifiers = ShortcutModifiers {
    ctrl: true,
    alt: false,
    shift: true,
    command: false,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ShortcutBindings {
    bindings: BTreeMap<String, Vec<KeyBinding>>,
}

impl Default for ShortcutBindings {
    fn default() -> Self {
        let mut bindings = BTreeMap::new();
        for command in Command::INVENTORY {
            let values = default_bindings(*command);
            if !values.is_empty() {
                bindings.insert(command.id().into(), values.to_vec());
            }
        }
        Self { bindings }
    }
}

impl ShortcutBindings {
    pub fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.bindings
            .retain(|id, _| Command::INVENTORY.iter().any(|command| command.id() == id));
        for command in Command::INVENTORY {
            if self.bindings.contains_key(command.id()) {
                continue;
            }
            let default = defaults.bindings_for(*command);
            if !default.is_empty() {
                self.bindings.insert(command.id().into(), default.to_vec());
            }
        }
        self
    }

    pub fn rebind(&mut self, command: Command, binding: KeyBinding) -> Result<(), String> {
        if let Some(conflict) = Command::INVENTORY.iter().copied().find(|other| {
            *other != command
                && self
                    .bindings_for(*other)
                    .iter()
                    .any(|existing| *existing == binding)
        }) {
            return Err(format!(
                "{} is already assigned to {}",
                binding.label(),
                conflict.id()
            ));
        }
        self.bindings.insert(command.id().into(), vec![binding]);
        Ok(())
    }

    pub fn clear(&mut self, command: Command) {
        self.bindings.insert(command.id().into(), Vec::new());
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn shortcut(&self, command: Command) -> String {
        let bindings = self.bindings_for(command);
        if bindings.is_empty() {
            return String::new();
        }
        bindings
            .iter()
            .map(|binding| binding.label())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    pub fn command_for_key(
        &self,
        key: egui::Key,
        modifiers: egui::Modifiers,
        keyboard_free: bool,
        workspace: WorkspaceTab,
    ) -> Option<Command> {
        Command::INVENTORY.iter().copied().find_map(|command| {
            if workspace == WorkspaceTab::Preview && command == Command::DropOnPlate {
                return None;
            }
            self.bindings_for(command)
                .iter()
                .any(|binding| {
                    binding.matches(key, modifiers)
                        && (keyboard_free || binding.modifiers.is_global())
                })
                .then_some(match command {
                    Command::CyclePanel(_) => Command::CyclePanel(modifiers.shift),
                    other => other,
                })
        })
    }

    fn bindings_for(&self, command: Command) -> &[KeyBinding] {
        self.bindings.get(command.id()).map_or(&[], Vec::as_slice)
    }
}

fn default_bindings(command: Command) -> &'static [KeyBinding] {
    use ShortcutKey as K;
    const OPEN: &[KeyBinding] = &[KeyBinding::new(K::O, CTRL_SHIFT)];
    const OPEN_PROJECT: &[KeyBinding] = &[KeyBinding::new(K::O, CTRL)];
    const SAVE: &[KeyBinding] = &[KeyBinding::new(K::S, CTRL)];
    const SAVE_AS: &[KeyBinding] = &[KeyBinding::new(K::S, CTRL_SHIFT)];
    const UNDO: &[KeyBinding] = &[KeyBinding::new(K::Z, CTRL)];
    const REDO: &[KeyBinding] = &[
        KeyBinding::new(K::Z, CTRL_SHIFT),
        KeyBinding::new(K::Y, CTRL),
    ];
    const DUPLICATE: &[KeyBinding] = &[KeyBinding::new(K::D, CTRL)];
    const DELETE: &[KeyBinding] = &[
        KeyBinding::new(K::X, NONE),
        KeyBinding::new(K::Delete, NONE),
    ];
    const SELECT_ALL: &[KeyBinding] = &[KeyBinding::new(K::A, NONE)];
    const HIDE: &[KeyBinding] = &[KeyBinding::new(K::H, NONE)];
    const UNHIDE: &[KeyBinding] = &[KeyBinding::new(K::H, ALT)];
    const MOVE: &[KeyBinding] = &[KeyBinding::new(K::G, NONE)];
    const ROTATE: &[KeyBinding] = &[KeyBinding::new(K::R, NONE)];
    const SCALE: &[KeyBinding] = &[KeyBinding::new(K::S, NONE)];
    const DROP: &[KeyBinding] = &[KeyBinding::new(K::B, NONE)];
    const ARRANGE: &[KeyBinding] = &[KeyBinding::new(K::A, SHIFT)];
    const SECTION: &[KeyBinding] = &[KeyBinding::new(K::C, NONE)];
    const HOLLOW: &[KeyBinding] = &[KeyBinding::new(K::H, CTRL)];
    const SUPPORTS: &[KeyBinding] = &[KeyBinding::new(K::T, NONE)];
    const MANUAL_SUPPORTS: &[KeyBinding] = &[KeyBinding::new(K::P, NONE)];
    const SLICE: &[KeyBinding] = &[KeyBinding::new(K::Enter, CTRL)];
    const EXPORT: &[KeyBinding] = &[KeyBinding::new(K::E, CTRL)];
    const RESET_VIEW: &[KeyBinding] = &[KeyBinding::new(K::Home, NONE)];
    const FRAME: &[KeyBinding] = &[KeyBinding::new(K::F, NONE)];
    const FRONT: &[KeyBinding] = &[KeyBinding::new(K::Num1, NONE)];
    const RIGHT: &[KeyBinding] = &[KeyBinding::new(K::Num3, NONE)];
    const TOP: &[KeyBinding] = &[KeyBinding::new(K::Num7, NONE)];
    const CYCLE: &[KeyBinding] = &[
        KeyBinding::new(K::Tab, NONE),
        KeyBinding::new(K::Tab, SHIFT),
    ];
    const PALETTE: &[KeyBinding] = &[KeyBinding::new(K::Space, CTRL)];
    const SHORTCUTS: &[KeyBinding] = &[
        KeyBinding::new(K::Slash, SHIFT),
        KeyBinding::new(K::Questionmark, NONE),
    ];
    const EXIT: &[KeyBinding] = &[KeyBinding::new(K::Q, CTRL)];
    match command {
        Command::Open => OPEN,
        Command::OpenProject => OPEN_PROJECT,
        Command::SaveProject => SAVE,
        Command::SaveProjectAs => SAVE_AS,
        Command::Undo => UNDO,
        Command::Redo => REDO,
        Command::Duplicate => DUPLICATE,
        Command::Delete => DELETE,
        Command::SelectAll => SELECT_ALL,
        Command::HideSelected => HIDE,
        Command::UnhideAll => UNHIDE,
        Command::Move => MOVE,
        Command::Rotate => ROTATE,
        Command::Scale => SCALE,
        Command::DropOnPlate => DROP,
        Command::AutoArrange => ARRANGE,
        Command::SectionToggle => SECTION,
        Command::Hollow => HOLLOW,
        Command::Supports => SUPPORTS,
        Command::ManualSupports => MANUAL_SUPPORTS,
        Command::Slice => SLICE,
        Command::Export => EXPORT,
        Command::ResetView => RESET_VIEW,
        Command::FrameSelection => FRAME,
        Command::ViewFront => FRONT,
        Command::ViewRight => RIGHT,
        Command::ViewTop => TOP,
        Command::CyclePanel(_) => CYCLE,
        Command::OpenPalette => PALETTE,
        Command::ShowShortcuts => SHORTCUTS,
        Command::Exit => EXIT,
        Command::AutoOrient
        | Command::Rotate90(_)
        | Command::FitToPlate
        | Command::Align(_)
        | Command::Distribute(_)
        | Command::ArrayCopy
        | Command::BatchMeshExport
        | Command::CutPreview
        | Command::Pack3D
        | Command::ImageLabel
        | Command::OuterWrap
        | Command::CycleSlicerBackend => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(key: ShortcutKey, modifiers: ShortcutModifiers) -> KeyBinding {
        KeyBinding::new(key, modifiers)
    }

    #[test]
    fn defaults_match_the_original_command_routing() {
        let bindings = ShortcutBindings::default();
        assert_eq!(bindings.shortcut(Command::Move), "G");
        assert_eq!(bindings.shortcut(Command::Redo), "Ctrl+Shift+Z / Ctrl+Y");
        assert_eq!(
            bindings.command_for_key(
                egui::Key::G,
                egui::Modifiers::NONE,
                true,
                WorkspaceTab::Prepare
            ),
            Some(Command::Move)
        );
        assert_eq!(
            bindings.command_for_key(
                egui::Key::B,
                egui::Modifiers::NONE,
                true,
                WorkspaceTab::Preview
            ),
            None
        );
    }

    #[test]
    fn rebind_rejects_conflicts_and_reset_restores_defaults() {
        let mut bindings = ShortcutBindings::default();
        let move_binding = binding(ShortcutKey::G, NONE);
        let error = bindings.rebind(Command::Rotate, move_binding).unwrap_err();
        assert!(error.contains("move"));
        assert_eq!(bindings.shortcut(Command::Rotate), "R");

        let custom = binding(ShortcutKey::U, CTRL_SHIFT);
        bindings.rebind(Command::Move, custom).unwrap();
        assert_eq!(bindings.shortcut(Command::Move), "Ctrl+Shift+U");
        assert_eq!(
            bindings.command_for_key(
                egui::Key::G,
                egui::Modifiers::NONE,
                true,
                WorkspaceTab::Prepare
            ),
            None
        );
        bindings.reset();
        assert_eq!(bindings, ShortcutBindings::default());
    }

    #[test]
    fn text_guards_apply_to_rebound_keys_and_global_shortcuts() {
        let mut bindings = ShortcutBindings::default();
        bindings
            .rebind(Command::Move, binding(ShortcutKey::M, CTRL))
            .unwrap();
        assert_eq!(
            bindings.command_for_key(
                egui::Key::M,
                egui::Modifiers::CTRL,
                false,
                WorkspaceTab::Prepare
            ),
            Some(Command::Move)
        );
        assert_eq!(
            bindings.command_for_key(
                egui::Key::R,
                egui::Modifiers::NONE,
                false,
                WorkspaceTab::Prepare
            ),
            None
        );
    }

    #[test]
    fn persisted_bindings_are_merged_with_new_defaults_and_clear_is_preserved() {
        let mut bindings = ShortcutBindings::default();
        bindings.clear(Command::FitToPlate);
        bindings
            .rebind(Command::Move, binding(ShortcutKey::M, NONE))
            .unwrap();
        bindings
            .bindings
            .insert("obsolete".into(), vec![binding(ShortcutKey::Q, NONE)]);
        let encoded = toml::to_string(&bindings).unwrap();
        let restored: ShortcutBindings = toml::from_str(&encoded).unwrap();
        assert!(restored.bindings.contains_key("obsolete"));
        let restored = restored.sanitized();
        assert_eq!(restored.shortcut(Command::Move), "M");
        assert!(restored.shortcut(Command::FitToPlate).is_empty());
        assert!(!restored.bindings.contains_key("obsolete"));
        assert_eq!(restored.shortcut(Command::Rotate), "R");
    }

    #[test]
    fn captured_egui_keys_round_trip_through_toml() {
        let captured = KeyBinding::from_input(
            egui::Key::F5,
            egui::Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        )
        .unwrap();
        let encoded = toml::to_string(&captured).unwrap();
        assert_eq!(toml::from_str::<KeyBinding>(&encoded).unwrap(), captured);
        assert!(captured.matches(
            egui::Key::F5,
            egui::Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            }
        ));
    }
}
