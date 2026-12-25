//! Shell quoting. Every value that warren hands to a shell (env snapshots,
//! download commands) goes through [`sq`] so that spaces, quotes, `$`,
//! backticks and multibyte text (e.g. Japanese) survive verbatim.

/// Single-quote a value for POSIX/zsh. Inside single quotes nothing is special,
/// so the only thing to handle is an embedded single quote, which we close the
/// quote for, emit an escaped `'`, and reopen.
pub fn sq(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::sq;

    #[test]
    fn plain() {
        assert_eq!(sq("abc"), "'abc'");
    }

    #[test]
    fn with_single_quote() {
        assert_eq!(sq("a'b"), "'a'\\''b'");
    }

    #[test]
    fn dollar_and_space_are_literal() {
        assert_eq!(sq("$RHOST x"), "'$RHOST x'");
    }
}
