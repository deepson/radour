//! Keyboard policy shared by GPUI and the device-free acceptance tests.
use super::layout::Mode;
use daw_lab_core::Param;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Action {
    Play,
    Loop,
    Zoom,
    Step(isize),
    SeekStart,
    Focus(Param),
    Level(i16),
    Fader(i16),
    Undo,
    Redo,
    Bypass,
    Rename,
    Find,
    Save(bool),
    Collapse,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Shortcut {
    Run(Action),
    Workspace(Mode),
    ClearSelection,
    CancelGesture,
    Text,
    Ignore,
}

#[derive(Default, Copy, Clone)]
pub struct Keys {
    pub writing: bool,
    pub dragging: bool,
    pub held: bool,
    pub shift: bool,
    pub command_modifier: bool,
}

impl Keys {
    pub fn resolve(self, key: &str) -> Shortcut {
        use Action::*;
        use Shortcut::*;
        if self.dragging {
            return match key {
                "escape" => CancelGesture,
                "space" if !self.writing && !self.held => Run(Play),
                _ => Ignore,
            };
        }
        if self.writing {
            return Text;
        }
        if matches!(key, "f3" | "f4" | "f5") && (self.held || self.shift || self.command_modifier) {
            return Ignore;
        }
        Run(match key {
            "space" | "l" | "f" if self.held => return Ignore,
            "space" => Play,
            "left" | "up" => Step(-1),
            "right" | "down" => Step(1),
            "l" => Loop,
            "f" => Zoom,
            "z" if self.shift => Redo,
            "z" => Undo,
            "y" => Redo,
            "/" => Find,
            "f2" => Rename,
            "f3" => return Workspace(Mode::Editor),
            "f4" => return Workspace(Mode::Mixer),
            "f5" => return Workspace(Mode::Split),
            "1" => Focus(Param::Gain),
            "2" => Focus(Param::Drive),
            "-" => Level(-1),
            "=" | "+" => Level(1),
            "escape" => return ClearSelection,
            _ => return Ignore,
        })
    }
}
