use anyhow::{ensure, Result};
use semver::Version;

/// Keep Windows' numeric resource fields representable. Build metadata never
/// grants permission to replace a package with the same precedence.
pub fn version(s: &str) -> Result<Version> {
    let v = Version::parse(s)?;
    ensure!(
        [v.major, v.minor, v.patch]
            .iter()
            .all(|&n| n <= u16::MAX as u64),
        "版本超出 Windows 资源字段的范围。"
    );
    Ok(v)
}
pub fn newer(candidate: &str, current: &str) -> Result<bool> {
    Ok(version(candidate)?
        .cmp_precedence(&version(current)?)
        .is_gt())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_prereleases_and_reject_downgrades() {
        for (to, from) in [
            ("1.1.0-beta.1", "1.0.11"),
            ("1.1.0-beta.11", "1.1.0-beta.2"),
            ("1.1.0", "1.1.0-beta.11"),
        ] {
            assert!(newer(to, from).unwrap());
            assert!(!newer(from, to).unwrap());
        }
        assert!(!newer("1.1.0+2", "1.1.0+1").unwrap());
        for bad in ["1.01.0", "1.0.1-beta.01", "65536.0.0", "1.1"] {
            assert!(version(bad).is_err())
        }
    }
}
