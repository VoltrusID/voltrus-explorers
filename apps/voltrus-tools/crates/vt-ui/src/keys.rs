//! Shortcut hints in the platform's own spelling. The app writes them the
//! macOS way (`⌘K`, `⇧⌘D`, `⌃1`); Windows and Linux bind Ctrl where macOS
//! binds ⌘ (see the key bindings), and spell it out: `Ctrl+K`,
//! `Ctrl+Shift+D`, `Ctrl+1`.

/// `text` with every macOS shortcut in it spelled for this platform.
pub fn shortcut(text: &str) -> String {
    if cfg!(target_os = "macos") {
        text.to_owned()
    } else {
        spelled_out(text)
    }
}

const MODIFIERS: [char; 4] = ['⌘', '⌃', '⌥', '⇧'];

/// `⇧⌘D` → `Ctrl+Shift+D`: modifiers in Windows' order (Ctrl, Alt, Shift),
/// then the key, up to the next space or punctuation that ends a phrase.
pub fn spelled_out(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if !MODIFIERS.contains(&c) {
            out.push(c);
            continue;
        }
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        let mut modifier = Some(c);
        while let Some(m) = modifier {
            match m {
                '⌘' | '⌃' => ctrl = true,
                '⌥' => alt = true,
                _ => shift = true,
            }
            modifier = chars.next_if(|next| MODIFIERS.contains(next));
        }
        let mut names = Vec::new();
        if ctrl {
            names.push("Ctrl");
        }
        if alt {
            names.push("Alt");
        }
        if shift {
            names.push("Shift");
        }
        out.push_str(&names.join("+"));
        let mut key = String::new();
        while let Some(next) =
            chars.next_if(|next| !next.is_whitespace() && !matches!(next, ',' | ';' | ')' | '.'))
        {
            key.push(next);
        }
        if !key.is_empty() {
            out.push('+');
            out.push_str(&key);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::spelled_out;

    #[test]
    fn mac_glyphs_become_ctrl_alt_shift() {
        assert_eq!(spelled_out("⌘K"), "Ctrl+K");
        assert_eq!(spelled_out("Split down  ⇧⌘D"), "Split down  Ctrl+Shift+D");
        assert_eq!(
            spelled_out("Show the address space  ⌘⇧B"),
            "Show the address space  Ctrl+Shift+B"
        );
        assert_eq!(
            spelled_out("⌃1 to ⌃9 send the first nine."),
            "Ctrl+1 to Ctrl+9 send the first nine."
        );
        assert_eq!(
            spelled_out("No devices yet. ⌘N adds one."),
            "No devices yet. Ctrl+N adds one."
        );
        assert_eq!(
            spelled_out("⌘L types in the send bar; ↑↓ walk"),
            "Ctrl+L types in the send bar; ↑↓ walk"
        );
        assert_eq!(spelled_out("READ  ⌃3"), "READ  Ctrl+3");
        assert_eq!(spelled_out("no shortcut here"), "no shortcut here");
    }
}
