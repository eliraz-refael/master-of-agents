//! Small helpers for text that moa shows or logs.

/// `s` on one line, every control character a space: a tag tmux prints in a list (a
/// `@moa_label`, last on its line) then never prints a line of its own, and a heading in
/// moa's prompts stays one line.
pub fn one_line(s: &str) -> String {
    s.replace(char::is_control, " ")
}

/// The first `n` characters of `text`.
pub fn cut(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// Whether an ask's text loses `c` when it is cleaned (A2): a control character other than
/// `\n` and `\t`, which takes DEL and the C1 controls too. An `ESC` would end a bracketed
/// paste early, a `\r` would send it. The one test: tmux's `set-buffer` check uses it too.
pub fn is_unpastable(c: char) -> bool {
    c.is_control() && c != '\n' && c != '\t'
}

/// `s` as one clean line of a listing: a terminal escape sequence goes whole (a CSI such as
/// a colour, a string such as an OSC title up to its BEL or ST, else ESC and the char after
/// it), every other control character is a space, and each run of whitespace is one space,
/// with none at the ends.
pub fn clean_line(s: &str) -> String {
    let mut kept = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            kept.push(if c.is_control() { ' ' } else { c });
            continue;
        }
        match chars.next() {
            // Parameters and intermediates, then one final byte (or anything else).
            Some('[') => {
                for c in chars.by_ref() {
                    if !('\x20'..='\x3f').contains(&c) {
                        break;
                    }
                }
            }
            // OSC, DCS, APC, PM and SOS: up to BEL or ST (ESC \).
            Some(']' | 'P' | '_' | '^' | 'X') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::clean_line;

    #[test]
    fn a_clean_line_drops_escapes_and_folds_whitespace() {
        assert_eq!(clean_line("  a\n\tb  c "), "a b c");
        assert_eq!(clean_line("\x1b[1;31mred\x1b[0m"), "red");
        assert_eq!(clean_line("x\x1b]0;title\x07y"), "xy");
        assert_eq!(clean_line("x\x1b]52;c;Zm9v\x1b\\y"), "xy");
        assert_eq!(clean_line("x\x1bcy\x7f\u{9b}z"), "xy z");
        // An escape cut short takes nothing after it.
        assert_eq!(clean_line("x\x1b"), "x");
        assert_eq!(clean_line("x\x1b]0;open"), "x");
        assert_eq!(clean_line("plain words"), "plain words");
    }
}
