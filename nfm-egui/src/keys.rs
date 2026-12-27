//! What a window's events are to copy mode.
use egui::Key as Egui;
pub use nfm_copy_mode::keys::{Event, Key, Modifiers};

/// What `event` types, or nothing if copy mode has no use for it.
pub fn typed(event: &egui::Event) -> Option<Event> {
    match event {
        egui::Event::Text(text) => Some(Event::Text(text.clone())),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => Some(Event::Key {
            key: named(*key)?,
            modifiers: Modifiers {
                alt: modifiers.alt,
                ctrl: modifiers.ctrl,
                shift: modifiers.shift,
                // `command` is this too, or else only another name for Ctrl.
                mac_cmd: modifiers.mac_cmd,
            },
        }),
        _ => None,
    }
}

/// Nothing for a key that only modifies others.
fn named(key: Egui) -> Option<Key> {
    Some(match key {
        Egui::ShiftLeft
        | Egui::ShiftRight
        | Egui::ControlLeft
        | Egui::ControlRight
        | Egui::AltLeft
        | Egui::AltRight
        | Egui::SuperLeft
        | Egui::SuperRight => return None,
        Egui::ArrowDown => Key::ArrowDown,
        Egui::ArrowLeft => Key::ArrowLeft,
        Egui::ArrowRight => Key::ArrowRight,
        Egui::ArrowUp => Key::ArrowUp,
        Egui::PageDown => Key::PageDown,
        Egui::PageUp => Key::PageUp,
        Egui::Enter => Key::Enter,
        Egui::Escape => Key::Escape,
        Egui::Backtick => Key::Backtick,
        Egui::CloseBracket => Key::CloseBracket,
        Egui::CloseCurlyBracket => Key::CloseCurlyBracket,
        Egui::Comma => Key::Comma,
        Egui::Equals => Key::Equals,
        Egui::Minus => Key::Minus,
        Egui::OpenBracket => Key::OpenBracket,
        Egui::OpenCurlyBracket => Key::OpenCurlyBracket,
        Egui::Period => Key::Period,
        Egui::Plus => Key::Plus,
        Egui::Questionmark => Key::Questionmark,
        Egui::Quote => Key::Quote,
        Egui::Semicolon => Key::Semicolon,
        Egui::Slash => Key::Slash,
        // A letter and a digit are named by themselves.
        key => match key.name().as_bytes() {
            [letter @ b'A'..=b'Z'] => Key::Letter(char::from(*letter)),
            [digit @ b'0'..=b'9'] => Key::Digit(digit - b'0'),
            _ => Key::Other,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_known_by_its_own_name_or_has_no_use() {
        // Those copy mode has no use for, and those that modify others.
        let mut other = 0;
        for key in Egui::ALL {
            let name = format!("{key:?}");
            let expected = match (name.as_bytes(), name.strip_prefix("Num")) {
                ([letter @ b'A'..=b'Z'], _) => format!("Letter({:?})", char::from(*letter)),
                (_, Some(digit)) => format!("Digit({digit})"),
                _ => name.clone(),
            };
            match named(*key) {
                Some(Key::Other) | None => other += 1,
                Some(known) => assert_eq!(format!("{known:?}"), expected),
            }
        }
        // 26 letters, 10 digits and the 22 named ones.
        assert_eq!(Egui::ALL.len() - other, 58);
    }

    #[test]
    fn a_window_s_events_are_what_copy_mode_is_typed() {
        let key = |key, pressed, modifiers| {
            typed(&egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            })
        };
        let press = |of| match key(of, true, egui::Modifiers::NONE) {
            Some(Event::Key { key, .. }) => Some(key),
            _ => None,
        };
        assert_eq!(press(Egui::A), Some(Key::Letter('A')));
        assert_eq!(press(Egui::Z), Some(Key::Letter('Z')));
        assert_eq!(press(Egui::Num0), Some(Key::Digit(0)));
        assert_eq!(press(Egui::Num9), Some(Key::Digit(9)));
        assert_eq!(press(Egui::Questionmark), Some(Key::Questionmark));
        assert_eq!(press(Egui::F5), Some(Key::Other));
        assert_eq!(press(Egui::ShiftLeft), None);
        assert_eq!(key(Egui::A, false, egui::Modifiers::NONE), None);
        // egui-winit sets the platform-neutral command bit alongside Ctrl on
        // Windows/Linux. It is an alias, not an additional held modifier.
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        assert_eq!(
            key(Egui::B, true, ctrl),
            Some(Event::Key {
                key: Key::Letter('B'),
                modifiers: Modifiers::CTRL
            })
        );
        assert_eq!(
            typed(&egui::Event::Text("ä".into())),
            Some(Event::Text("ä".into()))
        );
        assert_eq!(typed(&egui::Event::Copy), None);
    }
}
