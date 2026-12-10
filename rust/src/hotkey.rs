use super::*;

// Keep these key names in sync with frontend/src/lib/hotkeys.ts.
const KEYS: &[(&str, u32)] = &[
    ("A", b'A' as u32),
    ("B", b'B' as u32),
    ("C", b'C' as u32),
    ("D", b'D' as u32),
    ("E", b'E' as u32),
    ("F", b'F' as u32),
    ("G", b'G' as u32),
    ("H", b'H' as u32),
    ("I", b'I' as u32),
    ("J", b'J' as u32),
    ("K", b'K' as u32),
    ("L", b'L' as u32),
    ("M", b'M' as u32),
    ("N", b'N' as u32),
    ("O", b'O' as u32),
    ("P", b'P' as u32),
    ("Q", b'Q' as u32),
    ("R", b'R' as u32),
    ("S", b'S' as u32),
    ("T", b'T' as u32),
    ("U", b'U' as u32),
    ("V", b'V' as u32),
    ("W", b'W' as u32),
    ("X", b'X' as u32),
    ("Y", b'Y' as u32),
    ("Z", b'Z' as u32),
    ("0", b'0' as u32),
    ("1", b'1' as u32),
    ("2", b'2' as u32),
    ("3", b'3' as u32),
    ("4", b'4' as u32),
    ("5", b'5' as u32),
    ("6", b'6' as u32),
    ("7", b'7' as u32),
    ("8", b'8' as u32),
    ("9", b'9' as u32),
    ("F1", VK_F1.0 as u32),
    ("F2", VK_F2.0 as u32),
    ("F3", VK_F3.0 as u32),
    ("F4", VK_F4.0 as u32),
    ("F5", VK_F5.0 as u32),
    ("F6", VK_F6.0 as u32),
    ("F7", VK_F7.0 as u32),
    ("F8", VK_F8.0 as u32),
    ("F9", VK_F9.0 as u32),
    ("F10", VK_F10.0 as u32),
    ("F11", VK_F11.0 as u32),
    ("F12", VK_F12.0 as u32),
    ("F13", VK_F13.0 as u32),
    ("F14", VK_F14.0 as u32),
    ("F15", VK_F15.0 as u32),
    ("F16", VK_F16.0 as u32),
    ("F17", VK_F17.0 as u32),
    ("F18", VK_F18.0 as u32),
    ("F19", VK_F19.0 as u32),
    ("F20", VK_F20.0 as u32),
    ("F21", VK_F21.0 as u32),
    ("F22", VK_F22.0 as u32),
    ("F23", VK_F23.0 as u32),
    ("F24", VK_F24.0 as u32),
    ("Num0", VK_NUMPAD0.0 as u32),
    ("Num1", VK_NUMPAD1.0 as u32),
    ("Num2", VK_NUMPAD2.0 as u32),
    ("Num3", VK_NUMPAD3.0 as u32),
    ("Num4", VK_NUMPAD4.0 as u32),
    ("Num5", VK_NUMPAD5.0 as u32),
    ("Num6", VK_NUMPAD6.0 as u32),
    ("Num7", VK_NUMPAD7.0 as u32),
    ("Num8", VK_NUMPAD8.0 as u32),
    ("Num9", VK_NUMPAD9.0 as u32),
    ("Space", VK_SPACE.0 as u32),
    ("Insert", VK_INSERT.0 as u32),
    ("Delete", VK_DELETE.0 as u32),
    ("Home", VK_HOME.0 as u32),
    ("End", VK_END.0 as u32),
    ("PageUp", VK_PRIOR.0 as u32),
    ("PageDown", VK_NEXT.0 as u32),
    ("Up", VK_UP.0 as u32),
    ("Down", VK_DOWN.0 as u32),
    ("Left", VK_LEFT.0 as u32),
    ("Right", VK_RIGHT.0 as u32),
];

const MODIFIERS: [(HOT_KEY_MODIFIERS, &str); 4] = [
    (MOD_CONTROL, "Ctrl"),
    (MOD_ALT, "Alt"),
    (MOD_SHIFT, "Shift"),
    (MOD_WIN, "Win"),
];

impl Hotkey {
    pub(super) fn registration_id(self) -> i32 {
        // Use the combination as the ID so changing its action does not release the binding.
        (0x1000 | ((self.0 .0 & 0xf) << 8) | self.1) as i32
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').map(str::trim);
        let name = parts.next_back()?.to_ascii_uppercase();
        // Older versions accepted leading zeroes in function-key names.
        let name = if let Some(number) = name.strip_prefix('F').filter(|n| n.starts_with('0')) {
            let number = number.trim_start_matches('0');
            if number.is_empty() {
                return None;
            }
            format!("F{number}")
        } else {
            name
        };
        let &(_, key) = KEYS
            .iter()
            .find(|(label, _)| label.eq_ignore_ascii_case(&name))?;
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        for part in parts {
            let modifier = match part.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                "WIN" | "WINDOWS" => MOD_WIN,
                _ => return None,
            };
            modifiers |= modifier;
        }
        Some(Self(modifiers, key))
    }

    pub(super) fn label(self) -> String {
        let mut parts: Vec<_> = MODIFIERS
            .into_iter()
            .filter_map(|(bit, name)| (self.0 .0 & bit.0 != 0).then_some(name))
            .collect();
        let name = KEYS
            .iter()
            .find_map(|&(name, vk)| (self.1 == vk).then_some(name))
            .expect("Hotkey uses a supported virtual key");
        parts.push(name);
        parts.join("+")
    }
}

pub(super) struct Capture {
    generation: u64,
    token: u64,
    deadline: std::time::Instant,
}

impl App {
    pub(super) unsafe fn start_hotkey_capture(
        &mut self,
        generation: u64,
        token: u64,
        renew: bool,
    ) -> std::io::Result<()> {
        if self.privacy_locked || self.group_switch {
            return Err(preferences::invalid("当前无法录制快捷键"));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        if let Some(capture) = &mut self.active_hotkey_capture {
            if capture.generation == generation && capture.token == token {
                capture.deadline = deadline;
                return Ok(());
            }
        }
        if renew {
            return Err(preferences::invalid("快捷键录制已结束，请重新开始"));
        }
        if self.active_hotkey_capture.is_none() && !self.release_hotkeys() {
            self.restore_hotkeys();
            return Err(preferences::invalid("无法暂停全局快捷键，请重新录制"));
        }
        if let Some(previous) = self.active_hotkey_capture.replace(Capture {
            generation,
            token,
            deadline,
        }) {
            manager::hotkey_capture_ended(previous.generation, previous.token);
        }
        Ok(())
    }

    pub(super) unsafe fn end_hotkey_capture(
        &mut self,
        generation: Option<u64>,
        token: Option<u64>,
    ) {
        if self.active_hotkey_capture.as_ref().is_some_and(|capture| {
            generation.is_none_or(|value| capture.generation == value)
                && token.is_none_or(|value| capture.token == value)
        }) {
            let capture = self.active_hotkey_capture.take().unwrap();
            self.restore_hotkeys();
            if self.unregistered_hotkeys.iter().any(Option::is_some) {
                manager::hotkeys_changed(self);
            }
            manager::hotkey_capture_ended(capture.generation, capture.token);
        }
    }

    pub(super) unsafe fn poll_hotkey_capture(&mut self) {
        if self
            .active_hotkey_capture
            .as_ref()
            .is_some_and(|capture| std::time::Instant::now() >= capture.deadline)
        {
            self.end_hotkey_capture(None, None);
        } else if !self.group_switch
            && self.active_hotkey_capture.is_none()
            && self.restore_hotkeys()
        {
            manager::hotkeys_changed(self);
        }
    }

    pub(super) unsafe fn release_hotkeys(&mut self) -> bool {
        for key in [self.boss_key, self.lock_key].into_iter().flatten() {
            if self.unregistered_hotkeys.contains(&Some(key)) {
                continue;
            }
            if UnregisterHotKey(Some(self.hwnd), key.registration_id()).is_err() {
                return false;
            }
            if let Some(slot) = self
                .unregistered_hotkeys
                .iter_mut()
                .find(|slot| slot.is_none())
            {
                *slot = Some(key);
            }
        }
        true
    }

    pub(super) unsafe fn restore_hotkeys(&mut self) -> bool {
        let mut restored = false;
        for slot in &mut self.unregistered_hotkeys {
            if let Some(key) = *slot {
                if bind_hotkey(self.hwnd, key) {
                    *slot = None;
                    restored = true;
                }
            }
        }
        restored
    }
}

#[cfg(test)]
mod hotkey_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn supported_keys_round_trip_with_unique_registration_ids() {
        let names = (b'A'..=b'Z')
            .chain(b'0'..=b'9')
            .map(|key| char::from(key).to_string())
            .chain((1..=24).map(|number| format!("F{number}")))
            .chain((0..=9).map(|number| format!("Num{number}")))
            .chain(
                [
                    "Space", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Up", "Down",
                    "Left", "Right",
                ]
                .map(str::to_owned),
            );
        let mut ids = HashSet::from([tray_menu::ESCAPE_HOTKEY]);
        for name in names {
            for mask in 0..16 {
                let mut parts: Vec<&str> = ["Ctrl", "Alt", "Shift", "Win"]
                    .into_iter()
                    .enumerate()
                    .filter_map(|(bit, label)| (mask & (1 << bit) != 0).then_some(label))
                    .collect();
                parts.push(&name);
                let label = parts.join("+");
                let key = Hotkey::parse(&label).unwrap_or_else(|| panic!("invalid {label}"));
                assert_eq!(key.label(), label);
                assert!(
                    ids.insert(key.registration_id()),
                    "duplicate ID for {label}"
                );
            }
        }
    }

    #[test]
    fn accepts_legacy_hotkey_spelling() {
        for (input, expected) in [
            ("Alt+X", "Alt+X"),
            ("Ctrl+Alt+L", "Ctrl+Alt+L"),
            (" Ctrl + Alt + a ", "Ctrl+Alt+A"),
            ("  windows + control + f08 ", "Ctrl+Win+F8"),
            ("Ctrl+Control+A", "Ctrl+A"),
        ] {
            assert_eq!(Hotkey::parse(input).unwrap().label(), expected);
        }
    }

    #[test]
    fn rejects_invalid_hotkeys() {
        for invalid in [
            "",
            "Ctrl",
            "Alt+Shift",
            "Ctrl++A",
            "A+B",
            "Tab",
            "Esc",
            "Enter",
            "Backspace",
            "NumLock",
            "F25",
            "F00",
            "Num10",
        ] {
            assert!(Hotkey::parse(invalid).is_none(), "accepted {invalid}");
        }
    }
}
