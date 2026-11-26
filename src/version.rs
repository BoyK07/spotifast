//! The version people see, for builds that carry a fork revision.
//!
//! A fork build packs upstream `X.Y.Z` and its revision `n` into the Cargo
//! version `X.Y.(Z*100+n)`, which keeps the updater's `major.minor.patch`
//! ordering. People see `X.Y.Z.NNN` instead.

/// `build` as people read it: `0.17.201` is `0.17.2.001`. A version whose
/// patch is below 100 carries no revision and is returned unchanged, as is
/// anything that is not `major.minor.patch`.
pub fn display(build: &str) -> String {
    let mut parts = build.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return build.to_owned();
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !(digits(major) && digits(minor) && digits(patch)) {
        return build.to_owned();
    }
    match patch.parse::<u64>() {
        Ok(patch) if patch >= 100 => {
            format!("{major}.{minor}.{}.{:03}", patch / 100, patch % 100)
        }
        _ => build.to_owned(),
    }
}

/// The version of the running build, as people read it.
pub fn running() -> String {
    display(env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fork_revision_is_shown_as_a_fourth_number() {
        assert_eq!(display("0.17.201"), "0.17.2.001");
        assert_eq!(display("0.17.1099"), "0.17.10.099");
        assert_eq!(display("1.2.300"), "1.2.3.000");
    }

    #[test]
    fn a_version_without_a_revision_is_shown_as_it_is() {
        for plain in [
            "0.17.2",
            "0.17.99",
            "0.17.0",
            "1.0.0-rc1",
            "0.17",
            "1.2.3.4",
            "",
        ] {
            assert_eq!(display(plain), plain);
        }
    }

    #[test]
    fn a_version_that_is_not_numeric_is_shown_as_it_is() {
        for odd in ["a.b.c", "0.17.2x01", "0..201", "0.17.+201"] {
            assert_eq!(display(odd), odd);
        }
    }
}
