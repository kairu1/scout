//! Wording shared by the commands' human output.
//!
//! Owns: how a number, a count and a path under home are written for a
//! person. Refuses to know about: machine-readable formats, which never
//! use it, and stripping, which the caller does.
//! Exposes: `thousands`, `counted`, `tilde`.

use std::path::Path;

/// `18196` as `18,196`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `1 path`, `2 paths`.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

/// Replace a leading `$HOME` with `~`: shorter, and a username is nobody's
/// business when the output leaves the machine.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.filter(|h| !h.as_os_str().is_empty()).and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped_by_three() {
        let written = [0, 999, 1000, 18196, 1234567].map(thousands);
        assert_eq!(written, ["0", "999", "1,000", "18,196", "1,234,567"]);
        assert_eq!(counted(1, "path", "paths"), "1 path");
        assert_eq!(counted(0, "path", "paths"), "0 paths");
    }

    #[test]
    fn tilde_collapses_only_a_real_home_prefix() {
        let home = Some(Path::new("/home/agent"));
        assert_eq!(tilde(Path::new("/home/agent"), home), "~");
        assert_eq!(tilde(Path::new("/home/agent/p/x"), home), "~/p/x");
        // A sibling that merely shares the prefix must not collapse.
        assert_eq!(tilde(Path::new("/home/agentx/f"), home), "/home/agentx/f");
        assert_eq!(tilde(Path::new("/etc/scout"), home), "/etc/scout");
        assert_eq!(tilde(Path::new("/home/agent/p"), None), "/home/agent/p");
    }
}
