//! Key names an agent can press, mapped to what CDP needs.

pub struct Key {
    pub key: &'static str,
    pub code: &'static str,
    pub key_code: u32,
    pub text: &'static str,
}

const KEYS: &[Key] = &[
    Key { key: "Enter", code: "Enter", key_code: 13, text: "\r" },
    Key { key: "Tab", code: "Tab", key_code: 9, text: "" },
    Key { key: "Escape", code: "Escape", key_code: 27, text: "" },
    Key { key: "Backspace", code: "Backspace", key_code: 8, text: "" },
    Key { key: "Delete", code: "Delete", key_code: 46, text: "" },
    Key { key: " ", code: "Space", key_code: 32, text: " " },
    Key { key: "ArrowUp", code: "ArrowUp", key_code: 38, text: "" },
    Key { key: "ArrowDown", code: "ArrowDown", key_code: 40, text: "" },
    Key { key: "ArrowLeft", code: "ArrowLeft", key_code: 37, text: "" },
    Key { key: "ArrowRight", code: "ArrowRight", key_code: 39, text: "" },
    Key { key: "PageUp", code: "PageUp", key_code: 33, text: "" },
    Key { key: "PageDown", code: "PageDown", key_code: 34, text: "" },
    Key { key: "Home", code: "Home", key_code: 36, text: "" },
    Key { key: "End", code: "End", key_code: 35, text: "" },
];

/// Accepts names case-insensitively, plus a few aliases (esc, space, up...).
pub fn lookup(name: &str) -> Option<&'static Key> {
    let n = name.trim().to_ascii_lowercase();
    let canonical = match n.as_str() {
        "return" => "enter",
        "esc" => "escape",
        "space" | "spacebar" => " ",
        "up" => "arrowup",
        "down" => "arrowdown",
        "left" => "arrowleft",
        "right" => "arrowright",
        "del" => "delete",
        other => other,
    };
    KEYS.iter().find(|k| k.key.to_ascii_lowercase() == canonical)
}
