//! What is typed for a quick select, from egui's events: see `nfm_copy_mode::quick_select`.
use crate::copy_mode::CellPosition as SnapshotCell;
pub use nfm_copy_mode::quick_select::*;

pub enum InputAction {
    None,
    Cancel,
    Page(bool),
    Changed,
    Select { cell: SnapshotCell, shifted: bool },
}

/// Do what the event at `index` does in `quick`.
pub fn input(quick: &mut QuickSelect, events: &[egui::Event], index: usize) -> InputAction {
    match &events[index] {
        egui::Event::Key {
            key: egui::Key::Escape,
            pressed: true,
            ..
        } => InputAction::Cancel,
        egui::Event::Key {
            key: key @ (egui::Key::PageUp | egui::Key::PageDown),
            pressed: true,
            modifiers,
            ..
        } if *modifiers == egui::Modifiers::NONE => {
            InputAction::Page(*key == egui::Key::PageDown)
        }
        egui::Event::Key {
            key: egui::Key::Backspace,
            pressed: true,
            ..
        } => {
            quick.prefix.pop();
            InputAction::Changed
        }
        egui::Event::Text(text) => match quick.type_text(text) {
            Some(cell) => InputAction::Select {
                cell,
                shifted: shifted_hint(events, index),
            },
            None => InputAction::Changed,
        },
        _ => InputAction::None,
    }
}

/// Use the physical modifier from the paired key, not uppercase text (Caps Lock).
pub fn shifted_hint(events: &[egui::Event], text_index: usize) -> bool {
    matches!(text_index.checked_sub(1).and_then(|i| events.get(i)),
        Some(egui::Event::Key { pressed: true, modifiers, .. }) if modifiers.shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_completion_uses_key_modifier_instead_of_letter_case() {
        for shift in [false, true] {
            let events = vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers {
                        shift,
                        ..Default::default()
                    },
                },
                egui::Event::Text("A".into()),
            ];
            assert_eq!(shifted_hint(&events, 1), shift);
        }
        assert!(!shifted_hint(&[egui::Event::Text("A".into())], 0));
    }
}
