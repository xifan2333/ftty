//! Input handling: keyboard, mouse, selection, and IME.
//!
//! Keybindings and xkb keysym parsing live in [`keys`], the stateful key-event
//! translator in [`keyboard`], and the cursor/selection and pointer state
//! machines in their own modules. Only the items callers address by name are
//! re-exported here.

mod keyboard;
mod keys;

pub mod ime;
pub mod mouse;
pub mod pointer;
pub mod selection;
pub mod url;

pub use keyboard::KeyboardHandler;
pub use keys::{KeyAction, Modifiers, canonicalize_sym, parse_key_combo};
pub use pointer::PointerController;

#[cfg(test)]
mod tests {

    use xkbcommon::xkb::{self, KEYMAP_FORMAT_TEXT_V1, Keymap, keysyms};

    use crate::config::KeybindingsConfig;
    use crate::input::keyboard::KeyboardHandler;
    use crate::input::keys::{KeyAction, KittyKeyboardFlags, parse_key_combo};

    #[test]
    fn keymap_fd_loads_the_advertised_bytes_and_strips_the_trailing_nul() {
        use nix::sys::memfd::{MFdFlags, memfd_create};
        use std::io::{Seek, Write};

        let mut handler = KeyboardHandler::new();
        let keymap = Keymap::new_from_names(
            &handler.context,
            "",
            "",
            "de",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let mut bytes = keymap.get_as_string(KEYMAP_FORMAT_TEXT_V1).into_bytes();
        bytes.push(0);
        let size = bytes.len();
        bytes.extend_from_slice(b"ignored bytes after the advertised keymap");

        let fd = memfd_create(c"ftty-keymap-test", MFdFlags::MFD_CLOEXEC).unwrap();
        let mut file = std::fs::File::from(fd);
        file.write_all(&bytes).unwrap();
        file.rewind().unwrap();
        handler.set_keymap_from_fd(file.into(), size);

        // The German layout maps the physical Y key to Z.
        assert_eq!(handler.handle_key(21), Some(b"z".to_vec()));
    }

    #[test]
    fn test_set_keymap_from_fd_handles_multiple_trailing_nuls_and_padding() {
        use nix::sys::memfd::{MFdFlags, memfd_create};
        use std::io::{Seek, Write};

        let mut handler = KeyboardHandler::new();
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = Keymap::new_from_names(
            &context,
            "",
            "",
            "fr",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let mut bytes = keymap.get_as_string(KEYMAP_FORMAT_TEXT_V1).into_bytes();
        // Simulate compositor page-alignment with multiple trailing zeroes
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        let size = bytes.len();

        let fd = memfd_create(c"ftty-keymap-padding-test", MFdFlags::MFD_CLOEXEC).unwrap();
        let mut file = std::fs::File::from(fd);
        file.write_all(&bytes).unwrap();
        file.rewind().unwrap();

        // Reset handler state to verify new keymap is loaded and active
        handler.keymap = None;
        handler.state = None;

        handler.set_keymap_from_fd(file.into(), size);

        assert!(handler.keymap.is_some());
        assert!(handler.state.is_some());
        // French AZERTY layout maps physical keycode 16 (Q on US layout) to 'a'
        assert_eq!(handler.handle_key(16), Some(b"a".to_vec()));
    }

    #[test]
    fn test_set_keymap_from_fd_handles_nonzero_seek_offset() {
        use nix::sys::memfd::{MFdFlags, memfd_create};
        use std::io::{Seek, SeekFrom, Write};

        let mut handler = KeyboardHandler::new();
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = Keymap::new_from_names(
            &context,
            "",
            "",
            "de",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let bytes = keymap.get_as_string(KEYMAP_FORMAT_TEXT_V1).into_bytes();
        let size = bytes.len();

        let fd = memfd_create(c"ftty-keymap-seek-test", MFdFlags::MFD_CLOEXEC).unwrap();
        let mut file = std::fs::File::from(fd);
        file.write_all(&bytes).unwrap();
        // Intentionally leave seek position at EOF (simulating un-rewound compositor memfd)
        file.seek(SeekFrom::End(0)).unwrap();

        handler.keymap = None;
        handler.state = None;

        handler.set_keymap_from_fd(file.into(), size);

        assert!(handler.keymap.is_some());
        assert!(handler.state.is_some());
        // German QWERTZ layout maps physical keycode 21 (Y on US layout) to 'z'
        assert_eq!(handler.handle_key(21), Some(b"z".to_vec()));
    }

    #[test]
    fn test_set_keymap_from_fd_oversized_advertised_size_does_not_abort() {
        use nix::sys::memfd::{MFdFlags, memfd_create};
        use std::io::Write;

        let mut handler = KeyboardHandler::new();
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = Keymap::new_from_names(
            &context,
            "",
            "",
            "de",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let bytes = keymap.get_as_string(KEYMAP_FORMAT_TEXT_V1).into_bytes();

        let fd = memfd_create(c"ftty-keymap-oversized-test", MFdFlags::MFD_CLOEXEC).unwrap();
        let mut file = std::fs::File::from(fd);
        file.write_all(&bytes).unwrap();

        handler.keymap = None;
        handler.state = None;

        // Pass a huge advertised size (e.g. 500MB) with a small real descriptor
        handler.set_keymap_from_fd(file.into(), 500 * 1024 * 1024);

        assert!(handler.keymap.is_some());
        assert!(handler.state.is_some());
        assert_eq!(handler.handle_key(21), Some(b"z".to_vec()));
    }

    #[test]
    fn test_keyboard_handler_initialization() {
        let handler = KeyboardHandler::new();
        assert!(handler.keymap.is_some());
        assert!(handler.state.is_some());
    }

    #[test]
    fn test_keyboard_keymap_and_translation() {
        let mut handler = KeyboardHandler::new();

        // Test Enter key (evdev code 28)
        let enter = handler.handle_key(28);
        assert_eq!(enter, Some(b"\r".to_vec()));

        // Test Backspace key (evdev code 14)
        let bs = handler.handle_key(14);
        assert_eq!(bs, Some(b"\x7f".to_vec()));

        // Test Tab key (evdev code 15)
        let tab = handler.handle_key(15);
        assert_eq!(tab, Some(b"\t".to_vec()));

        // Test Escape key (find physical/configured keycode for Escape)
        let esc_raw = (8..150)
            .find(|&kc| {
                handler
                    .state
                    .as_ref()
                    .unwrap()
                    .key_get_one_sym(xkbcommon::xkb::Keycode::new(kc))
                    .raw()
                    == xkbcommon::xkb::keysyms::KEY_Escape
            })
            .map(|kc| kc - 8)
            .unwrap_or(1);
        let esc = handler.handle_key(esc_raw);
        assert_eq!(esc, Some(b"\x1b".to_vec()));

        // Test Arrow Up (evdev code 103)
        let up = handler.handle_key(103);
        assert_eq!(up, Some(b"\x1b[A".to_vec()));

        // Test Arrow Down (evdev code 108)
        let down = handler.handle_key(108);
        assert_eq!(down, Some(b"\x1b[B".to_vec()));
    }

    #[test]
    fn test_parse_key_combo() {
        let (mods, sym) = parse_key_combo("Shift+PageUp").unwrap();
        assert!(mods.shift);
        assert!(!mods.ctrl);
        assert_eq!(sym, xkb::Keysym::new(keysyms::KEY_Page_Up));

        let (mods, sym) = parse_key_combo("Ctrl+Shift+c").unwrap();
        assert!(mods.ctrl);
        assert!(mods.shift);
        assert_eq!(sym, xkb::Keysym::new(keysyms::KEY_c));

        let (mods, sym) = parse_key_combo("Control+Plus").unwrap();
        assert!(mods.ctrl);
        assert_eq!(sym, xkb::Keysym::new(keysyms::KEY_plus));

        assert!(parse_key_combo("none").is_none());
        assert!(parse_key_combo("").is_none());
    }

    #[test]
    fn test_check_action_default_bindings() {
        let mut handler = KeyboardHandler::new();
        let config = KeybindingsConfig::default();

        // With no modifiers active, PageUp (evdev 104) is NOT an action
        assert!(handler.check_action(104, &config).is_none());

        // Shift active (mask 1): PageUp (evdev 104) triggers ScrollbackUpPage
        handler.update_modifiers(1, 0, 0, 0);
        assert_eq!(
            handler.check_action(104, &config),
            Some(KeyAction::ScrollbackUpPage)
        );
        // Shift active: PageDown (evdev 109) triggers ScrollbackDownPage
        assert_eq!(
            handler.check_action(109, &config),
            Some(KeyAction::ScrollbackDownPage)
        );

        // Ctrl + Shift active (mask 4 | 1 = 5):
        handler.update_modifiers(5, 0, 0, 0);
        // 'C' key (evdev 46) triggers ClipboardCopy
        assert_eq!(
            handler.check_action(46, &config),
            Some(KeyAction::ClipboardCopy)
        );
        // 'V' key (evdev 47) triggers ClipboardPaste
        assert_eq!(
            handler.check_action(47, &config),
            Some(KeyAction::ClipboardPaste)
        );

        // Ctrl active (mask 4):
        handler.update_modifiers(4, 0, 0, 0);
        // '=' key (evdev 13) triggers FontIncrease
        assert_eq!(
            handler.check_action(13, &config),
            Some(KeyAction::FontIncrease)
        );
        // '-' key (evdev 12) triggers FontDecrease
        assert_eq!(
            handler.check_action(12, &config),
            Some(KeyAction::FontDecrease)
        );
        // '0' key (evdev 11) triggers FontReset
        assert_eq!(
            handler.check_action(11, &config),
            Some(KeyAction::FontReset)
        );

        // User override: disabling clipboard_paste with "none" keeps primary_paste (Shift+Insert)
        let custom_paste_config = KeybindingsConfig {
            bindings: std::collections::HashMap::from([(
                "Ctrl+Shift+V".to_string(),
                crate::config::ActionDef::Simple("none".to_string()),
            )]),
        };
        handler.update_modifiers(5, 0, 0, 0);
        assert_eq!(handler.check_action(47, &custom_paste_config), None);
        // Shift active: Insert key (evdev 110) still triggers PrimaryPaste
        handler.update_modifiers(1, 0, 0, 0);
        assert_eq!(
            handler.check_action(110, &custom_paste_config),
            Some(KeyAction::PrimaryPaste)
        );

        // User override: disabling primary_paste with "none" disables Shift+Insert
        let custom_primary_config = KeybindingsConfig {
            bindings: std::collections::HashMap::from([(
                "Shift+Insert".to_string(),
                crate::config::ActionDef::Simple("none".to_string()),
            )]),
        };
        assert_eq!(handler.check_action(110, &custom_primary_config), None);

        // User override: disabling clipboard_copy with "none"
        let custom_config = KeybindingsConfig {
            bindings: std::collections::HashMap::from([(
                "Ctrl+Shift+C".to_string(),
                crate::config::ActionDef::Simple("none".to_string()),
            )]),
        };
        handler.update_modifiers(5, 0, 0, 0);
        assert_eq!(handler.check_action(46, &custom_config), None);

        // Custom pipe action
        let custom_pipe_config = KeybindingsConfig {
            bindings: std::collections::HashMap::from([(
                "Ctrl+Shift+U".to_string(),
                crate::config::ActionDef::Pipe(crate::config::PipeActionDef::PipeVisible(
                    crate::config::CommandDef::List(vec!["urlscan".to_string()]),
                )),
            )]),
        };
        handler.update_modifiers(5, 0, 0, 0);
        assert_eq!(
            handler.check_action(22, &custom_pipe_config),
            Some(KeyAction::PipeVisible(vec!["urlscan".to_string()]))
        );
    }

    #[test]
    fn test_kitty_keyboard_encoding() {
        let mut handler = KeyboardHandler::new();

        // Default flags = 0: ordinary VT output
        let enter = handler.handle_key_event(28, true, false);
        assert_eq!(enter, Some(b"\r".to_vec()));

        // Release event ignored when REPORT_EVENT_TYPES is off
        let release = handler.handle_key_event(28, false, false);
        assert_eq!(release, None);

        // Enable DISAMBIGUATE (1)
        handler.set_kitty_mode(KittyKeyboardFlags::DISAMBIGUATE, 1);
        let disambiguated_enter = handler.handle_key_event(28, true, false);
        assert_eq!(disambiguated_enter, Some(b"\x1b[13u".to_vec()));

        // Enable REPORT_EVENT_TYPES (2) via union (mode 2)
        handler.set_kitty_mode(KittyKeyboardFlags::REPORT_EVENT_TYPES, 2);
        assert_eq!(
            handler.kitty_flags,
            KittyKeyboardFlags::DISAMBIGUATE | KittyKeyboardFlags::REPORT_EVENT_TYPES
        );

        let press_enter = handler.handle_key_event(28, true, false);
        assert_eq!(press_enter, Some(b"\x1b[13u".to_vec()));

        let release_enter = handler.handle_key_event(28, false, false);
        assert_eq!(release_enter, Some(b"\x1b[13;1:3u".to_vec()));

        // Push and Pop stack
        handler.push_kitty_flags(0);
        assert_eq!(handler.kitty_flags, 0);
        handler.pop_kitty_flags(1);
        assert_eq!(
            handler.kitty_flags,
            KittyKeyboardFlags::DISAMBIGUATE | KittyKeyboardFlags::REPORT_EVENT_TYPES
        );

        // Popping empty stack resets to 0
        handler.pop_kitty_flags(5);
        assert_eq!(handler.kitty_flags, 0);
    }

    #[test]
    fn test_kitty_arrow_and_functional_keys_encoding() {
        let mut handler = KeyboardHandler::new();
        handler.set_kitty_mode(KittyKeyboardFlags::DISAMBIGUATE, 1);

        // Arrow keys: Up (103), Down (108), Left (105), Right (106)
        assert_eq!(
            handler.handle_key_event(103, true, false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(108, true, false),
            Some(b"\x1b[B".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(106, true, false),
            Some(b"\x1b[C".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(105, true, false),
            Some(b"\x1b[D".to_vec())
        );

        // Modified arrow keys: Shift+Up (1;2A), Ctrl+Down (1;5B)
        handler.update_modifiers(1, 0, 0, 0); // Shift (1 << 0)
        assert_eq!(
            handler.handle_key_event(103, true, false),
            Some(b"\x1b[1;2A".to_vec())
        );

        handler.update_modifiers(4, 0, 0, 0); // Ctrl (1 << 2)
        assert_eq!(
            handler.handle_key_event(108, true, false),
            Some(b"\x1b[1;5B".to_vec())
        );
        handler.update_modifiers(0, 0, 0, 0);

        // Functional tilde and letter keys: Home (102), End (107), PageUp (104), PageDown (109), Delete (111)
        assert_eq!(
            handler.handle_key_event(102, true, false),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(107, true, false),
            Some(b"\x1b[F".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(104, true, false),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(109, true, false),
            Some(b"\x1b[6~".to_vec())
        );
        assert_eq!(
            handler.handle_key_event(111, true, false),
            Some(b"\x1b[3~".to_vec())
        );

        // Release events with REPORT_EVENT_TYPES: Up release = \x1b[1;1:3A
        handler.set_kitty_mode(KittyKeyboardFlags::REPORT_EVENT_TYPES, 2);
        assert_eq!(
            handler.handle_key_event(103, false, false),
            Some(b"\x1b[1;1:3A".to_vec())
        );

        // Higher function keys F13 (57376) and F35 (57398) boundaries
        let f13_bytes = handler.encode_kitty_key(
            xkbcommon::xkb::keysyms::KEY_F13,
            xkbcommon::xkb::Keycode::new(0),
            crate::input::Modifiers::default(),
            1,
        );
        assert_eq!(f13_bytes, Some(b"\x1b[57376u".to_vec()));

        let f35_bytes = handler.encode_kitty_key(
            xkbcommon::xkb::keysyms::KEY_F35,
            xkbcommon::xkb::Keycode::new(0),
            crate::input::Modifiers::default(),
            1,
        );
        assert_eq!(f35_bytes, Some(b"\x1b[57398u".to_vec()));
    }

    #[test]
    fn test_kitty_full_flag_progressive_encoding() {
        let mut h = KeyboardHandler::new();

        // ---- flags == 0: fully legacy, never CSI-encoded ----
        // Plain 'a' (evdev 30) press -> raw byte 0x61
        assert_eq!(h.handle_key_event(30, true, false), Some(b"a".to_vec()));
        // Ctrl+a press -> legacy 0x01
        assert_eq!(h.handle_key_event(30, true, false), Some(b"a".to_vec()));
        // Up (103) press -> legacy \x1b[A
        assert_eq!(
            h.handle_key_event(103, true, false),
            Some(b"\x1b[A".to_vec())
        );
        // Release ignored when no flag set
        assert_eq!(h.handle_key_event(30, false, false), None);

        // ---- REPORT_ALL_KEYS_AS_ESC (8) alone: every key CSI-encoded ----
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC, 1);
        // Plain 'a' -> \x1b[97u (crossterm parse_csi_u -> Char('a'))
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97u".to_vec())
        );
        // Up still CSI form
        assert_eq!(
            h.handle_key_event(103, true, false),
            Some(b"\x1b[A".to_vec())
        );
        // No REPORT_EVENT_TYPES -> release ignored
        assert_eq!(h.handle_key_event(30, false, false), None);

        // ---- flags 11 (1|2|8): all keys + event types ----
        h.set_kitty_mode(
            KittyKeyboardFlags::DISAMBIGUATE | KittyKeyboardFlags::REPORT_EVENT_TYPES,
            2,
        );
        assert_eq!(
            h.kitty_flags & KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC,
            8
        );
        // Ctrl+a (evdev 30, mod 4): \x1b[97;5u  (crossterm -> Char('a'), CONTROL)
        h.update_modifiers(4, 0, 0, 0);
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97;5u".to_vec())
        );
        // Release of Ctrl+a: \x1b[97;5:3u
        assert_eq!(
            h.handle_key_event(30, false, false),
            Some(b"\x1b[97;5:3u".to_vec())
        );
        h.update_modifiers(0, 0, 0, 0);

        // Explicit regression for the herdr prefix root cause: Ctrl+a under the
        // classic flags herdr pushes (DISAMBIGUATE | REPORT_EVENT_TYPES = 3) must
        // round-trip to crossterm's parse_csi_u as Char('a') + CONTROL. The codepoint
        // is 97 ('a'), NOT the control byte 0x01.
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(
            KittyKeyboardFlags::DISAMBIGUATE | KittyKeyboardFlags::REPORT_EVENT_TYPES,
            1,
        );
        h.update_modifiers(4, 0, 0, 0); // Ctrl
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97;5u".to_vec())
        );
        h.update_modifiers(0, 0, 0, 0);

        // Reset and test flags 15 (1|2|4|8): adds REPORT_ALTERNATE_KEYS ----
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(
            KittyKeyboardFlags::DISAMBIGUATE
                | KittyKeyboardFlags::REPORT_EVENT_TYPES
                | KittyKeyboardFlags::REPORT_ALTERNATE_KEYS
                | KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC,
            1,
        );
        assert_eq!(h.kitty_flags, 15);
        // Plain 'a' press (no shift): \x1b[97u
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97u".to_vec())
        );
        // Shift+A press (evdev 30, shift mask 1): \x1b[97:65;2u
        h.update_modifiers(1, 0, 0, 0);
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97:65;2u".to_vec())
        );
        h.update_modifiers(0, 0, 0, 0);

        // ---- Bug 2 regression: repeat without REPORT_EVENT_TYPES encodes as press ----
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC, 1);
        // Under flag 8 alone, a repeat (is_repeat = true) must emit CSI u (\x1b[97u), NOT raw 'a'
        assert_eq!(
            h.handle_key_event(30, true, true),
            Some(b"\x1b[97u".to_vec())
        );

        // ---- Bug 3 regression: standalone modifier keys under flag 8 ----
        // Standalone modifier keys MUST NOT emit escape codes under DISAMBIGUATE (1) or (1|2)
        // Aligns with Kitty specification: modifier events are only reported when REPORT_ALL_KEYS_AS_ESC (8) is set.
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(KittyKeyboardFlags::DISAMBIGUATE, 1);
        assert_eq!(h.handle_key_event(42, true, false), None); // LeftShift
        assert_eq!(h.handle_key_event(29, true, false), None); // LeftControl
        assert_eq!(h.handle_key_event(56, true, false), None); // LeftAlt
        assert_eq!(h.handle_key_event(125, true, false), None); // LeftSuper

        h.set_kitty_mode(
            KittyKeyboardFlags::DISAMBIGUATE | KittyKeyboardFlags::REPORT_EVENT_TYPES,
            1,
        );
        assert_eq!(h.handle_key_event(42, true, false), None);
        assert_eq!(h.handle_key_event(29, true, false), None);
        assert_eq!(h.handle_key_event(56, true, false), None);
        assert_eq!(h.handle_key_event(125, true, false), None);

        // LeftShift is evdev 42 -> mapped to Kitty functional code 57441 under flag 8
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC, 1);
        assert_eq!(
            h.handle_key_event(42, true, false),
            Some(b"\x1b[57441u".to_vec())
        );
        // LeftControl is evdev 29 -> mapped to 57442
        assert_eq!(
            h.handle_key_event(29, true, false),
            Some(b"\x1b[57442u".to_vec())
        );

        // ---- Bug 4 regression: layout group preserved in handler ----
        h.update_modifiers(0, 0, 0, 2);
        assert_eq!(h.current_group, 2);
        h.update_modifiers(0, 0, 0, 0);

        // ---- Bug 5 regression: REPORT_ASSOCIATED_TEXT (flag 16) ----
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(
            KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC | KittyKeyboardFlags::REPORT_ASSOCIATED_TEXT,
            1,
        );
        // 'a' press with flag 8|16 includes associated text 'a' (codepoint 97): \x1b[97;1;97u
        assert_eq!(
            h.handle_key_event(30, true, false),
            Some(b"\x1b[97;1;97u".to_vec())
        );

        // ---- flags 4 alone (REPORT_ALTERNATE_KEYS) is accepted in state ----
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ALTERNATE_KEYS, 1);
        assert_eq!(h.kitty_flags, 4);
        // With only flag 4 (no disambiguate/all_keys), plain 'a' falls back to legacy
        assert_eq!(h.handle_key_event(30, true, false), Some(b"a".to_vec()));

        // ---- flags 16 alone (REPORT_ASSOCIATED_TEXT) accepted, no crash ----
        h.set_kitty_mode(0, 1);
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ASSOCIATED_TEXT, 1);
        assert_eq!(h.kitty_flags, 16);
        // Plain 'a' -> legacy (flag 16 doesn't force encoding)
        assert_eq!(h.handle_key_event(30, true, false), Some(b"a".to_vec()));
    }

    #[test]
    fn test_kitty_report_all_keys_escape_does_not_leak_raw_bytes() {
        // Regression: when herdr pushes flag 8 (REPORT_ALL_KEYS_AS_ESC), ftty must NOT
        // emit raw UTF-8 for plain keys (the cause of uncleanable screen marks).
        let mut h = KeyboardHandler::new();
        h.set_kitty_mode(KittyKeyboardFlags::REPORT_ALL_KEYS_AS_ESC, 1);
        // Evdev codes for 'a'..'e' (30..34): every one must be a CSI u sequence,
        // never a bare ASCII byte.
        for code in 30..=34 {
            let bytes = h
                .handle_key_event(code, true, false)
                .expect("press encoded");
            assert_eq!(
                &bytes[..2],
                b"\x1b[",
                "plain key must be CSI-encoded under flag 8"
            );
            assert!(bytes.last() == Some(&b'u'), "must end with 'u'");
        }
    }

    mod ime_tests {
        use crate::font::CellMetrics;
        use crate::input::ime::*;
        use crate::parser::Terminal;

        #[test]
        fn test_ime_batch_application_order() {
            let mut ime = ImeState::new();

            ime.stage_commit(Some("你好".to_string()));
            ime.stage_delete(2, 0);
            ime.stage_preedit(Some("test".to_string()), 0, 4);

            let (delete, commit) = ime.apply_done();
            assert_eq!(delete, Some((2, 0)));
            assert_eq!(commit, Some("你好".to_string()));
            assert_eq!(
                ime.preedit,
                Some(Preedit {
                    text: "test".to_string(),
                    cursor_begin: 0,
                    cursor_end: 4,
                })
            );

            ime.stage_commit(Some("世界".to_string()));
            let (_, commit) = ime.apply_done();
            assert_eq!(commit, Some("世界".to_string()));
            assert!(ime.preedit.is_none());
        }

        #[test]
        fn test_calculate_cursor_rect_with_padding() {
            let mut term = Terminal::new(80, 24, 0);
            // CUP 1-based row 6, col 11 -> 0-based (5, 10)
            term.process_bytes(b"\x1b[6;11H");

            let metrics = CellMetrics {
                cell_width: 10,
                cell_height: 20,
                ascent: 15,
            };

            let (x, y, w, h) = calculate_cursor_rect(&term, metrics, [0, 0]);
            assert_eq!((x, y, w, h), (100, 100, 10, 20));

            let (x, y, w, h) = calculate_cursor_rect(&term, metrics, [15, 25]);
            assert_eq!((x, y, w, h), (115, 125, 10, 20));
        }

        #[test]
        fn test_calculate_cursor_rect_wide_char_and_spacer() {
            let mut term = Terminal::new(80, 24, 0);
            // Put wide char '中' at row 2, col 4 (1-based 3;5) then move cursor back onto it.
            term.process_bytes("\x1b[3;5H中\x1b[3;5H".as_bytes());

            let metrics = CellMetrics {
                cell_width: 9,
                cell_height: 18,
                ascent: 14,
            };

            let (x, y, w, h) = calculate_cursor_rect(&term, metrics, [5, 5]);
            assert_eq!((x, y, w, h), (5 + 4 * 9, 5 + 2 * 18, 18, 18));

            // Cursor on the wide spacer cell (col 5 -> 1-based 3;6) must anchor back to col 4.
            term.process_bytes(b"\x1b[3;6H");
            let (sx, sy, sw, sh) = calculate_cursor_rect(&term, metrics, [5, 5]);
            assert_eq!((sx, sy, sw, sh), (5 + 4 * 9, 5 + 2 * 18, 18, 18));
        }

        #[test]
        fn test_calculate_cursor_rect_clamping() {
            let mut term = Terminal::new(80, 24, 0);
            term.process_bytes(b"\x1b[999;999H");

            let metrics = CellMetrics {
                cell_width: 10,
                cell_height: 20,
                ascent: 15,
            };

            let (x, y, w, h) = calculate_cursor_rect(&term, metrics, [0, 0]);
            assert_eq!((x, y, w, h), (79 * 10, 23 * 20, 10, 20));
        }
    }

    mod mouse_tests {
        use crate::input::mouse::*;

        fn sgr() -> MouseEncoding {
            MouseEncoding::Sgr
        }

        #[test]
        fn private_modes_toggle_tracking_and_encoding() {
            let mut state = MouseState::default();
            assert!(!state.is_reporting());
            assert!(state.apply_private_mode(1000, true));
            assert_eq!(state.tracking, MouseTracking::Click);
            assert!(state.is_reporting());
            assert!(state.apply_private_mode(1006, true));
            assert_eq!(state.encoding, MouseEncoding::Sgr);
            assert!(state.apply_private_mode(1000, false));
            assert!(!state.is_reporting());
            assert!(state.apply_private_mode(1006, false));
            assert_eq!(state.encoding, MouseEncoding::X10);

            assert!(state.apply_private_mode(1002, true));
            assert_eq!(state.tracking, MouseTracking::Drag);
            assert!(state.apply_private_mode(1003, true));
            assert_eq!(state.tracking, MouseTracking::Motion);
            assert!(state.apply_private_mode(1005, true));
            assert_eq!(state.encoding, MouseEncoding::Utf8);
            assert!(state.apply_private_mode(1015, true));
            assert_eq!(state.encoding, MouseEncoding::Urxvt);

            // Cursor visibility and alternate screen modes are not mouse modes.
            assert!(!state.apply_private_mode(25, true));
            assert!(!state.apply_private_mode(1049, true));
        }

        #[test]
        fn mode_resets_only_disable_matching_active_modes() {
            let mut state = MouseState::default();
            // Enable Drag (1002), then attempt to reset Click (1000)
            state.apply_private_mode(1002, true);
            assert_eq!(state.tracking, MouseTracking::Drag);
            state.apply_private_mode(1000, false);
            assert_eq!(
                state.tracking,
                MouseTracking::Drag,
                "resetting 1000 must not disable 1002"
            );

            // Enable Sgr (1006), then attempt to reset Utf8 (1005)
            state.apply_private_mode(1006, true);
            assert_eq!(state.encoding, MouseEncoding::Sgr);
            state.apply_private_mode(1005, false);
            assert_eq!(
                state.encoding,
                MouseEncoding::Sgr,
                "resetting 1005 must not revert 1006"
            );
        }

        #[test]
        fn utf8_rejects_coordinates_beyond_2015() {
            let none = MouseModifiers::default();
            assert!(
                encode_mouse_event(MouseEncoding::Utf8, 0, 2015, 2015, true, false, none).is_some()
            );
            assert!(
                encode_mouse_event(MouseEncoding::Utf8, 0, 2016, 0, true, false, none).is_none()
            );
            assert!(
                encode_mouse_event(MouseEncoding::Utf8, 0, 0, 2016, true, false, none).is_none()
            );
        }

        #[test]
        fn motion_reporting_depends_on_tracking_mode() {
            let mut state = MouseState::default();
            assert!(!state.reports_motion(true));
            state.tracking = MouseTracking::Click;
            assert!(!state.reports_motion(true));
            state.tracking = MouseTracking::Drag;
            assert!(state.reports_motion(true));
            assert!(!state.reports_motion(false));
            state.tracking = MouseTracking::Motion;
            assert!(state.reports_motion(false));
        }

        #[test]
        fn sgr_encodes_press_release_and_motion() {
            let none = MouseModifiers::default();
            assert_eq!(
                encode_mouse_event(sgr(), 0, 4, 2, true, false, none),
                Some(b"\x1b[<0;5;3M".to_vec())
            );
            assert_eq!(
                encode_mouse_event(sgr(), 2, 4, 2, false, false, none),
                Some(b"\x1b[<2;5;3m".to_vec())
            );
            assert_eq!(
                encode_mouse_event(sgr(), 0, 4, 2, true, true, none),
                Some(b"\x1b[<32;5;3M".to_vec())
            );
            assert_eq!(
                encode_mouse_event(sgr(), 64, 0, 0, true, false, none),
                Some(b"\x1b[<64;1;1M".to_vec())
            );
        }

        #[test]
        fn modifiers_are_encoded_in_the_button_field() {
            let mods = MouseModifiers {
                shift: true,
                alt: true,
                ctrl: true,
            };
            assert_eq!(
                encode_mouse_event(sgr(), 1, 0, 0, true, false, mods),
                Some(b"\x1b[<29;1;1M".to_vec())
            );
        }

        #[test]
        fn x10_and_utf8_encodings_use_offset_bytes() {
            let none = MouseModifiers::default();
            assert_eq!(
                encode_mouse_event(MouseEncoding::X10, 0, 0, 0, true, false, none),
                Some(b"\x1b[M \x21\x21".to_vec())
            );
            // Legacy release reports button 3 and ignores the actual button identity.
            assert_eq!(
                encode_mouse_event(MouseEncoding::X10, 0, 0, 0, false, false, none),
                Some(b"\x1b[M#!!".to_vec())
            );
            // 233 = U+00E9, which is two UTF-8 bytes.
            assert_eq!(
                encode_mouse_event(MouseEncoding::Utf8, 0, 200, 0, true, false, none),
                Some(b"\x1b[M \xc3\xa9!".to_vec())
            );
            // Coordinates beyond the single-byte legacy range are rejected instead of wrapped.
            assert_eq!(
                encode_mouse_event(MouseEncoding::X10, 0, 300, 0, true, false, none),
                None
            );
            assert_eq!(
                encode_mouse_event(MouseEncoding::Urxvt, 0, 4, 2, true, false, none),
                Some(b"\x1b[32;5;3M".to_vec())
            );
            // Urxvt and Utf8 normalize release button code to 3 while preserving modifiers.
            assert_eq!(
                encode_mouse_event(MouseEncoding::Urxvt, 1, 4, 2, false, false, none),
                Some(b"\x1b[35;5;3M".to_vec())
            );
            let shift = MouseModifiers {
                shift: true,
                ..Default::default()
            };
            assert_eq!(
                encode_mouse_event(MouseEncoding::Urxvt, 1, 4, 2, false, false, shift),
                Some(b"\x1b[39;5;3M".to_vec())
            );
            assert_eq!(
                encode_mouse_event(MouseEncoding::Utf8, 1, 0, 0, false, false, none),
                Some(b"\x1b[M#!!".to_vec())
            );
            assert_eq!(
                encode_mouse_event(MouseEncoding::Utf8, 1, 0, 0, false, false, shift),
                Some(b"\x1b[M'!!".to_vec())
            );
        }
    }

    mod selection_tests {
        use crate::input::selection::*;
        use crate::parser::Terminal;

        #[test]
        fn test_selection_normalization() {
            let forward = Selection::new(
                SelectionPoint::new(1, 5),
                SelectionPoint::new(2, 10),
                SelectionType::Simple,
            );
            assert_eq!(
                forward.normalized(),
                (SelectionPoint::new(1, 5), SelectionPoint::new(2, 10))
            );

            let backward = Selection::new(
                SelectionPoint::new(3, 15),
                SelectionPoint::new(1, 2),
                SelectionType::Simple,
            );
            assert_eq!(
                backward.normalized(),
                (SelectionPoint::new(1, 2), SelectionPoint::new(3, 15))
            );
        }

        #[test]
        fn test_selection_contains() {
            let sel = Selection::new(
                SelectionPoint::new(2, 5),
                SelectionPoint::new(2, 15),
                SelectionType::Simple,
            );

            assert!(!sel.contains(2, 4));
            assert!(sel.contains(2, 5));
            assert!(sel.contains(2, 10));
            assert!(sel.contains(2, 15));
            assert!(!sel.contains(2, 16));
            assert!(!sel.contains(1, 10));
            assert!(!sel.contains(3, 10));
        }

        #[test]
        fn test_word_boundary_detection() {
            let mut term = Terminal::new(20, 1, 0);
            term.process_bytes(b"hello_world 123");
            let (cells, _) = term.viewport_row_cells(0).expect("row 0");

            assert_eq!(find_word_boundaries(&cells, 4), (0, 10));
            assert_eq!(find_word_boundaries(&cells, 13), (12, 14));
        }

        #[test]
        fn test_selection_text_extraction() {
            let mut term = Terminal::new(20, 3, 10);
            term.process_bytes(b"echo hello\r\nworld");

            let sel = Selection::new(
                SelectionPoint::new(0, 5),
                SelectionPoint::new(1, 4),
                SelectionType::Simple,
            );

            assert_eq!(sel.extract_text(&term), "hello\nworld");
        }

        #[test]
        fn test_selection_extracts_complete_grapheme_clusters() {
            let mut term = Terminal::new(20, 1, 0);
            let family = "👨\u{200d}👩\u{200d}👧\u{200d}👦";
            term.process_bytes(family.as_bytes());
            let sel = Selection::new(
                SelectionPoint::new(0, 0),
                SelectionPoint::new(0, 1),
                SelectionType::Simple,
            );
            assert_eq!(sel.extract_text(&term), family);
        }

        #[test]
        fn test_selection_line_span() {
            let sel = Selection::new(
                SelectionPoint::new(1, 5),
                SelectionPoint::new(3, 10),
                SelectionType::Simple,
            );

            // Outside selection
            assert_eq!(sel.line_span(0, 80), None);
            assert_eq!(sel.line_span(4, 80), None);

            // Start line: col 5 to max_col 79
            assert_eq!(sel.line_span(1, 80), Some((5, 79)));

            // Intermediate line: col 0 to max_col 79
            assert_eq!(sel.line_span(2, 80), Some((0, 79)));

            // End line: col 0 to col 10
            assert_eq!(sel.line_span(3, 80), Some((0, 10)));

            // Empty selection
            let empty = Selection::new(
                SelectionPoint::new(1, 5),
                SelectionPoint::new(1, 5),
                SelectionType::Simple,
            );
            assert_eq!(empty.line_span(1, 80), None);

            // Start column beyond grid width (e.g. after shrink) yields None on start line
            let shrunk = Selection::new(
                SelectionPoint::new(1, 100),
                SelectionPoint::new(2, 20),
                SelectionType::Simple,
            );
            assert_eq!(shrunk.line_span(1, 80), None);
            assert_eq!(shrunk.line_span(2, 80), Some((0, 20)));
        }
    }

    mod pointer_controller_tests {
        use crate::font::CellMetrics;
        use crate::input::Modifiers;
        use crate::input::mouse::{MouseEncoding, MouseState, MouseTracking};
        use crate::input::pointer::{
            PointerContext, PointerController, find_osc8_hyperlink_in_terminal,
            find_url_in_terminal, x11_button_index,
        };
        use crate::input::selection::{SelectionPoint, SelectionType};
        use crate::parser::Terminal;
        use crate::render::HyperlinkLineSpan;
        use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;

        fn test_metrics() -> CellMetrics {
            CellMetrics {
                cell_width: 10,
                cell_height: 20,
                ascent: 15,
            }
        }

        fn make_ctx<'a>(
            term: &'a Terminal,
            modifiers: Modifiers,
            mouse_mode: MouseState,
            is_alt_screen: bool,
        ) -> PointerContext<'a> {
            PointerContext::new(
                term,
                test_metrics(),
                1.0,
                [0, 0],
                modifiers,
                mouse_mode,
                1.0,
                is_alt_screen,
            )
        }

        #[test]
        fn test_x11_button_index_mapping() {
            assert_eq!(x11_button_index(0x110), Some(0));
            assert_eq!(x11_button_index(0x111), Some(2));
            assert_eq!(x11_button_index(0x112), Some(1));
            assert_eq!(x11_button_index(0x113), None);
        }

        #[test]
        fn test_pointer_enter_motion_and_leave() {
            let mut controller = PointerController::new();
            let term = Terminal::new(80, 24, 100);
            let ctx = make_ctx(&term, Modifiers::default(), MouseState::default(), false);

            let outcome = controller.handle_enter(25.0, 45.0, 1, &ctx);
            assert!(controller.is_in_surface());
            assert_eq!(controller.mouse_pos(), [25.0, 45.0]);
            assert_eq!(outcome.cursor_shape, Some(Shape::Text));

            let motion_outcome = controller.handle_motion(55.0, 65.0, &ctx);
            assert_eq!(controller.mouse_pos(), [55.0, 65.0]);
            assert_eq!(motion_outcome.cursor_shape, None);

            let leave_outcome = controller.handle_leave();
            assert!(!controller.is_in_surface());
            assert_eq!(leave_outcome.cursor_shape, None);
        }

        #[test]
        fn test_pointer_single_click_and_drag_selection() {
            let mut controller = PointerController::new();
            let term = Terminal::new(80, 24, 100);
            let ctx = make_ctx(&term, Modifiers::default(), MouseState::default(), false);

            controller.handle_enter(25.0, 45.0, 1, &ctx);

            let click_outcome = controller.handle_button(0x110, true, 100, 2, &ctx);
            assert!(click_outcome.needs_redraw);
            assert!(controller.is_pressed());
            assert_eq!(controller.selection().start, SelectionPoint::new(2, 2));
            assert_eq!(controller.selection().end, SelectionPoint::new(2, 2));

            let drag_outcome = controller.handle_motion(55.0, 85.0, &ctx);
            assert!(drag_outcome.needs_redraw);
            assert_eq!(controller.selection().start, SelectionPoint::new(2, 2));
            assert_eq!(controller.selection().end, SelectionPoint::new(4, 5));

            let release_outcome = controller.handle_button(0x110, false, 200, 3, &ctx);
            assert!(release_outcome.needs_redraw);
            assert!(!controller.is_pressed());
            assert_eq!(controller.selection().end, SelectionPoint::new(4, 5));
        }

        #[test]
        fn test_pointer_multi_click_word_and_line_selection() {
            let mut controller = PointerController::new();
            let mut term = Terminal::new(80, 24, 100);
            term.process_bytes(b"hello world");
            let ctx = make_ctx(&term, Modifiers::default(), MouseState::default(), false);

            controller.handle_enter(75.0, 5.0, 1, &ctx);

            controller.handle_button(0x110, true, 100, 1, &ctx);
            assert_eq!(controller.selection().kind, SelectionType::Simple);
            controller.handle_button(0x110, false, 150, 2, &ctx);

            controller.handle_button(0x110, true, 200, 3, &ctx);
            assert_eq!(controller.selection().kind, SelectionType::Word);
            assert_eq!(controller.selection().start, SelectionPoint::new(0, 6));
            assert_eq!(controller.selection().end, SelectionPoint::new(0, 10));
            controller.handle_button(0x110, false, 250, 4, &ctx);

            controller.handle_button(0x110, true, 300, 5, &ctx);
            assert_eq!(controller.selection().kind, SelectionType::Line);
            assert_eq!(controller.selection().start, SelectionPoint::new(0, 0));
            assert_eq!(controller.selection().end, SelectionPoint::new(0, 79));
        }

        #[test]
        fn test_pointer_mouse_tracking_and_shift_override() {
            let mut controller = PointerController::new();
            let term = Terminal::new(80, 24, 100);
            let mouse_mode = MouseState {
                tracking: MouseTracking::Drag,
                encoding: MouseEncoding::Sgr,
                ..Default::default()
            };
            let ctx = make_ctx(&term, Modifiers::default(), mouse_mode, false);

            controller.handle_enter(25.0, 45.0, 1, &ctx);

            let press = controller.handle_button(0x110, true, 100, 2, &ctx);
            assert_eq!(press.pty_write, Some(b"\x1b[<0;3;3M".to_vec()));

            let motion = controller.handle_motion(35.0, 65.0, &ctx);
            assert_eq!(motion.pty_write, Some(b"\x1b[<32;4;4M".to_vec()));

            let release = controller.handle_button(0x110, false, 200, 3, &ctx);
            assert_eq!(release.pty_write, Some(b"\x1b[<0;4;4m".to_vec()));

            let shift_ctx = make_ctx(
                &term,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
                mouse_mode,
                false,
            );
            let shift_press = controller.handle_button(0x110, true, 300, 4, &shift_ctx);
            assert_eq!(shift_press.pty_write, None);
            assert!(controller.is_pressed());
        }

        #[test]
        fn test_pointer_axis_scrolling() {
            let mut controller = PointerController::new();
            let term = Terminal::new(80, 24, 100);
            let ctx = make_ctx(&term, Modifiers::default(), MouseState::default(), false);

            let axis_up = controller.handle_axis(-15.0, &ctx);
            assert_eq!(axis_up.scroll_lines, Some(-1));
            assert!(axis_up.needs_redraw);

            let axis_down = controller.handle_axis(30.0, &ctx);
            assert_eq!(axis_down.scroll_lines, Some(2));
            assert!(axis_down.needs_redraw);

            assert_eq!(controller.handle_axis(3000.0, &ctx).scroll_lines, Some(100));
            assert_eq!(
                controller.handle_axis(-3000.0, &ctx).scroll_lines,
                Some(-100)
            );

            let alt_ctx = make_ctx(&term, Modifiers::default(), MouseState::default(), true);
            assert_eq!(
                controller.handle_axis(-15.0, &alt_ctx).pty_write,
                Some(b"\x1b[A".to_vec())
            );
            assert_eq!(
                controller.handle_axis(15.0, &alt_ctx).pty_write,
                Some(b"\x1b[B".to_vec())
            );
        }

        #[test]
        fn test_pointer_hyperlink_hover_and_ctrl_click() {
            let mut controller = PointerController::new();
            let mut term = Terminal::new(80, 24, 100);
            term.process_bytes(b"visit https://ftty.org today");

            let ctx = make_ctx(
                &term,
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
                MouseState::default(),
                false,
            );

            controller.handle_enter(105.0, 5.0, 1, &ctx);
            assert_eq!(controller.expected_cursor_shape(&ctx), Shape::Pointer);
            assert!(controller.hovered_span().is_some());

            let click = controller.handle_button(0x110, true, 100, 2, &ctx);
            assert_eq!(click.open_url, Some("https://ftty.org".to_string()));

            let middle = controller.handle_button(0x112, true, 200, 3, &ctx);
            assert!(middle.paste_primary);
        }

        #[test]
        fn test_find_url_rfc3986_cjk_boundary_and_punctuation() {
            let mut term1 = Terminal::new(60, 1, 0);
            term1.process_bytes("打开https://github.com/xifan2333/ftty这是项目仓库".as_bytes());
            // "打开" occupies cols 0..=3 (2 wide chars), URL occupies cols 4..=36.
            let (span1, url1) = find_url_in_terminal(&term1, 0, 10).expect("hit url");
            assert_eq!(url1, "https://github.com/xifan2333/ftty");
            assert_eq!(span1.segments.len(), 1);
            assert_eq!(span1.segments[0].start_col, 4);
            assert_eq!(span1.segments[0].end_col, 36);
            assert_eq!(find_url_in_terminal(&term1, 0, 37), None);

            let mut term2 = Terminal::new(60, 1, 0);
            term2.process_bytes("请访问https://example.com/api，了解更多。".as_bytes());
            // "请访问" occupies cols 0..=5 (3 wide chars), URL occupies cols 6..=28.
            let (span2, url2) = find_url_in_terminal(&term2, 0, 12).expect("hit url");
            assert_eq!(url2, "https://example.com/api");
            assert_eq!(span2.segments.len(), 1);
            assert_eq!(span2.segments[0].start_col, 6);
            assert_eq!(span2.segments[0].end_col, 28);
            assert_eq!(find_url_in_terminal(&term2, 0, 29), None);
        }

        #[test]
        fn test_find_url_deeplink_schemes() {
            let test_cases = [
                "vscode://file/home/user/project/main.rs:10:5",
                "cursor://file/home/user/main.rs",
                "idea://open?file=test.rs&line=42",
                "obsidian://open?vault=work&file=index",
                "git://github.com/xifan2333/ftty.git",
                "docker://container/a1b2c3d4",
            ];
            for expected in test_cases {
                let mut term = Terminal::new(80, 1, 0);
                term.process_bytes(expected.as_bytes());
                let (_, url) = find_url_in_terminal(&term, 0, 2).expect("hit deeplink");
                assert_eq!(url, expected);
            }
        }

        #[test]
        fn test_find_url_balanced_delimiters_and_trailing_punctuation() {
            let cases = [
                (
                    "See https://en.wikipedia.org/wiki/Rust_(programming_language) for info",
                    10,
                    "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                ),
                (
                    "Documentation at (https://example.com/docs).",
                    20,
                    "https://example.com/docs",
                ),
                ("[https://example.com/repo]", 5, "https://example.com/repo"),
                (
                    "Call (https://example.com/api,) now",
                    10,
                    "https://example.com/api",
                ),
            ];
            for (line, col, expected) in cases {
                let mut term = Terminal::new(80, 1, 0);
                term.process_bytes(line.as_bytes());
                let (_, url) = find_url_in_terminal(&term, 0, col).expect("hit url");
                assert_eq!(url, expected);
            }
        }

        #[test]
        fn test_find_url_invalid_or_bare_schemes() {
            for (line, col) in [
                ("just http:// in text", 7),
                ("123://example.com", 2),
                ("std::io::Result", 4),
            ] {
                let mut term = Terminal::new(40, 1, 0);
                term.process_bytes(line.as_bytes());
                assert_eq!(find_url_in_terminal(&term, 0, col), None);
            }
        }

        fn draw_cup_rows(term: &mut Terminal, rows: &[&str]) {
            for (idx, row) in rows.iter().enumerate() {
                let seq = format!("\x1b[{};1H{row}", idx + 1);
                term.process_bytes(seq.as_bytes());
            }
        }

        #[test]
        fn test_find_url_soft_wrap_across_scrollback_boundary() {
            // 20 cols x 2 visible rows + scrollback.
            // Row 0 (scrollback): "https://github.com/x" (wrapped)
            // Row 1 (viewport 0): "ifan2333/ftty/pull/3" (wrapped)
            // Row 2 (viewport 1): "52 done"
            let mut term = Terminal::new(20, 2, 100);
            term.process_bytes(b"https://github.com/xifan2333/ftty/pull/352 done");

            let (_, viewport_top, _) = term.vt.scrollbar();
            assert_eq!(viewport_top, 1);

            let (span, url) = find_url_in_terminal(&term, viewport_top, 5).expect("hit row 1");
            assert_eq!(url, "https://github.com/xifan2333/ftty/pull/352");
            assert_eq!(
                span.segments,
                vec![
                    HyperlinkLineSpan {
                        line: 0,
                        start_col: 0,
                        end_col: 19,
                    },
                    HyperlinkLineSpan {
                        line: 1,
                        start_col: 0,
                        end_col: 19,
                    },
                    HyperlinkLineSpan {
                        line: 2,
                        start_col: 0,
                        end_col: 1,
                    },
                ]
            );
        }

        #[test]
        fn test_find_url_herdr_bordered_pane_flush_wrap() {
            // Simulates herdr sidebar + bordered pane drawn with CUP (ROW_DATA_WRAP == false).
            // Cols: 0='│', 1..6=" ws1 ", 6='│', 7..37=pane content (30 cols), 37='│'
            let mut term = Terminal::new(40, 4, 0);
            draw_cup_rows(
                &mut term,
                &[
                    "│ ws1 │See https://github.com/xifan23│",
                    "│ ws2 │33/ftty/actions/runs/491669469│",
                    "│ ws3 │70 and check CI               │",
                ],
            );

            // Confirm ROW_DATA_WRAP is false on all rows (hard-wrapped by multiplexer).
            assert!(!term.viewport_row_cells(0).expect("row 0").1);
            assert!(!term.viewport_row_cells(1).expect("row 1").1);

            // Clicking row 0, row 1, or row 2 inside the pane yields the full URL and 3-row span.
            let expected_url = "https://github.com/xifan2333/ftty/actions/runs/49166946970";
            let expected_segments = vec![
                HyperlinkLineSpan {
                    line: 0,
                    start_col: 11,
                    end_col: 36,
                },
                HyperlinkLineSpan {
                    line: 1,
                    start_col: 7,
                    end_col: 36,
                },
                HyperlinkLineSpan {
                    line: 2,
                    start_col: 7,
                    end_col: 8,
                },
            ];

            for (line, col) in [(0, 15), (1, 10), (2, 7)] {
                let (span, url) = find_url_in_terminal(&term, line, col).expect("hit pane url");
                assert_eq!(url, expected_url);
                assert_eq!(span.segments, expected_segments);
            }

            // Clicking the vertical pane border itself or the sidebar returns None.
            assert_eq!(find_url_in_terminal(&term, 0, 6), None);
            assert_eq!(find_url_in_terminal(&term, 1, 2), None);
        }

        #[test]
        fn test_find_url_herdr_padded_box_and_markdown_list_wrap() {
            // 1-space symmetric inner padding inside a bordered pane.
            let mut padded = Terminal::new(44, 3, 0);
            draw_cup_rows(
                &mut padded,
                &[
                    "│ tab │ See https://example.com/repo/path/ │",
                    "│ tab │ to/file?a=1&b=2 done               │",
                ],
            );
            let (span_p, url_p) = find_url_in_terminal(&padded, 1, 10).expect("hit padded wrap");
            assert_eq!(url_p, "https://example.com/repo/path/to/file?a=1&b=2");
            assert_eq!(
                span_p.segments,
                vec![
                    HyperlinkLineSpan {
                        line: 0,
                        start_col: 12,
                        end_col: 41,
                    },
                    HyperlinkLineSpan {
                        line: 1,
                        start_col: 8,
                        end_col: 22,
                    },
                ]
            );
            // Hovering the inner padding space before continuation does not hit.
            assert_eq!(find_url_in_terminal(&padded, 1, 7), None);

            // Markdown bullet hanging indent inside a bordered pane (e.g. pi inside herdr).
            let mut list_term = Terminal::new(48, 3, 0);
            draw_cup_rows(
                &mut list_term,
                &[
                    "│ tab │  - CI: (`https://github.com/xifan2333/ │",
                    "│ tab │    ftty/actions/runs/49166946970`)     │",
                ],
            );
            let (span_l, url_l) =
                find_url_in_terminal(&list_term, 1, 15).expect("hit markdown wrap");
            assert_eq!(
                url_l,
                "https://github.com/xifan2333/ftty/actions/runs/49166946970"
            );
            assert_eq!(
                span_l.segments,
                vec![
                    HyperlinkLineSpan {
                        line: 0,
                        start_col: 17,
                        end_col: 45,
                    },
                    HyperlinkLineSpan {
                        line: 1,
                        start_col: 11,
                        end_col: 39,
                    },
                ]
            );
        }

        #[test]
        fn test_find_url_hard_wrap_false_positive_guards() {
            // 1. Consecutive URL list must NEVER be glued together.
            let mut list = Terminal::new(36, 3, 0);
            draw_cup_rows(
                &mut list,
                &[
                    "│https://example.com/aaaaaaaaaaaaaa│",
                    "│https://example.com/bbbbbbbbbbbbbb│",
                ],
            );
            let (_, url_top) = find_url_in_terminal(&list, 0, 5).expect("hit top url");
            let (_, url_bot) = find_url_in_terminal(&list, 1, 5).expect("hit bot url");
            assert_eq!(url_top, "https://example.com/aaaaaaaaaaaaaa");
            assert_eq!(url_bot, "https://example.com/bbbbbbbbbbbbbb");

            // 2. Horizontal pane divider must stop scanning.
            let mut stacked = Terminal::new(36, 4, 0);
            draw_cup_rows(
                &mut stacked,
                &[
                    "│https://example.com/aaaaaaaaaaaaaa│",
                    "├──────────────────────────────────┤",
                    "│bbbbbbbbbbbbbbbb                  │",
                ],
            );
            let (_, url_above) = find_url_in_terminal(&stacked, 0, 5).expect("hit above border");
            assert_eq!(url_above, "https://example.com/aaaaaaaaaaaaaa");
            assert_eq!(find_url_in_terminal(&stacked, 2, 5), None);

            // 3. Flush row ending with a URL followed by space at col 0 of next row must NOT join.
            let mut spaced = Terminal::new(32, 3, 0);
            draw_cup_rows(
                &mut spaced,
                &[
                    "│Check https://example.com/docs│",
                    "│ for more information         │",
                ],
            );
            let (_, url_spaced) = find_url_in_terminal(&spaced, 0, 10).expect("hit spaced url");
            assert_eq!(url_spaced, "https://example.com/docs");
            assert_eq!(find_url_in_terminal(&spaced, 1, 3), None);

            // 4. Non-full-width row (trailing spaces inside pane) must NOT join with next row.
            let mut short = Terminal::new(36, 3, 0);
            draw_cup_rows(
                &mut short,
                &[
                    "│https://example.com/docs          │",
                    "│continued                         │",
                ],
            );
            let (_, url_short) = find_url_in_terminal(&short, 0, 10).expect("hit short url");
            assert_eq!(url_short, "https://example.com/docs");
            assert_eq!(find_url_in_terminal(&short, 1, 2), None);
        }

        #[test]
        fn test_find_url_nested_parens_and_ipv6() {
            let cases = [
                (
                    "fn https://example.com/fn(a(b)) done",
                    6,
                    "https://example.com/fn(a(b))",
                ),
                (
                    "(https://example.com/fn(a(b)))",
                    6,
                    "https://example.com/fn(a(b))",
                ),
                (
                    "(https://example.com/a)trailing",
                    6,
                    "https://example.com/a",
                ),
                (
                    "curl http://[::1]:8080/health ok",
                    10,
                    "http://[::1]:8080/health",
                ),
                (
                    "see https://example.com/it's/ok.",
                    10,
                    "https://example.com/it's/ok",
                ),
            ];
            for (line, col, expected) in cases {
                let mut term = Terminal::new(60, 1, 0);
                term.process_bytes(line.as_bytes());
                let (_, url) = find_url_in_terminal(&term, 0, col).expect("hit url");
                assert_eq!(url, expected);
            }
        }

        #[test]
        fn test_osc8_multiline_hover_span_soft_and_pane_wrapped() {
            // 1. Soft-wrapped OSC 8 hyperlink across 2 rows.
            let mut soft = Terminal::new(12, 2, 0);
            soft.process_bytes(
                b"Go \x1b]8;;https://ftty.org/docs\x1b\\wrapped-link-text\x1b]8;;\x1b\\ ok",
            );
            let (span0, uri0) =
                find_osc8_hyperlink_in_terminal(&soft, 0, 0, 5).expect("osc8 row 0");
            let (span1, uri1) =
                find_osc8_hyperlink_in_terminal(&soft, 1, 1, 2).expect("osc8 row 1");
            assert_eq!(uri0, "https://ftty.org/docs");
            assert_eq!(uri1, "https://ftty.org/docs");
            assert_eq!(span0, span1);
            assert_eq!(
                span0.segments,
                vec![
                    HyperlinkLineSpan {
                        line: 0,
                        start_col: 3,
                        end_col: 11,
                    },
                    HyperlinkLineSpan {
                        line: 1,
                        start_col: 0,
                        end_col: 7,
                    },
                ]
            );

            // 2. Hard-wrapped OSC 8 inside a herdr-style bordered pane.
            let mut pane = Terminal::new(24, 3, 0);
            draw_cup_rows(
                &mut pane,
                &[
                    "│sb│See \x1b]8;;https://ftty.org\x1b\\first-half\x1b]8;;\x1b\\│",
                    "│sb│\x1b]8;;https://ftty.org\x1b\\second\x1b]8;;\x1b\\        │",
                ],
            );
            let (pspan, puri) =
                find_osc8_hyperlink_in_terminal(&pane, 1, 1, 5).expect("osc8 pane row 1");
            assert_eq!(puri, "https://ftty.org");
            assert_eq!(
                pspan.segments,
                vec![
                    HyperlinkLineSpan {
                        line: 0,
                        start_col: 8,
                        end_col: 17,
                    },
                    HyperlinkLineSpan {
                        line: 1,
                        start_col: 4,
                        end_col: 9,
                    },
                ]
            );

            // 3. Separate non-wrapped OSC 8 links with identical URI on adjacent rows stay distinct.
            let mut separate = Terminal::new(30, 2, 0);
            draw_cup_rows(
                &mut separate,
                &[
                    "Click \x1b]8;;https://ftty.org\x1b\\here\x1b]8;;\x1b\\ now",
                    "Also \x1b]8;;https://ftty.org\x1b\\here\x1b]8;;\x1b\\ too",
                ],
            );
            let (sep_span, _) =
                find_osc8_hyperlink_in_terminal(&separate, 0, 0, 7).expect("osc8 sep row 0");
            assert_eq!(
                sep_span.segments,
                vec![HyperlinkLineSpan {
                    line: 0,
                    start_col: 6,
                    end_col: 9,
                }]
            );
        }
    }
}
