use anyhow::{Result, ensure};
use semver::{Version, VersionReq};

/// Interpret an exact version, a caret range, or whitespace-separated comparisons.
/// Partial comparator operands have zero-valued missing components.
pub fn compatible(range: &str, version: &str) -> Result<bool> {
    let version = Version::parse(version)?;
    let mut clauses = Vec::new();
    for token in range.split_whitespace() {
        let prefix = [">=", "<=", ">", "<", "^", "="]
            .into_iter()
            .find(|op| token.starts_with(op))
            .unwrap_or_default();
        let operand = &token[prefix.len()..];
        let normalized = if !prefix.is_empty() && !operand.contains(['-', '+']) {
            match operand.matches('.').count() {
                0 => format!("{operand}.0.0"),
                1 => format!("{operand}.0"),
                _ => operand.to_owned(),
            }
        } else {
            operand.to_owned()
        };
        let target = Version::parse(&normalized)?;
        let op = if prefix.is_empty() { "=" } else { prefix };
        clauses.push(format!("{op}{target}"));
    }
    ensure!(!clauses.is_empty(), "expected a version range");
    Ok(VersionReq::parse(&clauses.join(", "))?.matches(&version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_major_caret_stays_within_the_minor_line() {
        let range = "^0.1.0";
        assert!(compatible(range, "0.1.0").unwrap());
        assert!(compatible(range, "0.1.1").unwrap());
        assert!(!compatible(range, "0.0.9").unwrap());
        assert!(!compatible(range, "0.2.0").unwrap());
        assert!(!compatible(range, "1.0.0").unwrap());
    }

    #[test]
    fn exact_caret_and_intersection() {
        assert!(!compatible("1.0.0", "1.0.1").unwrap());
        assert!(compatible("^1.0.0", "1.2.0").unwrap());
        assert!(!compatible("^1.0.0", "2.0.0").unwrap());
        assert!(compatible(">=3.10 <3.13", "3.12.8").unwrap());
        assert!(!compatible(">=3.10 <3.13", "3.13.0").unwrap());
        assert!(compatible(">3.10", "3.10.1").unwrap());
        assert!(!compatible("<=3.10", "3.10.1").unwrap());
        assert!(compatible(">=22", "22.0.0").unwrap());
        assert!(compatible(">=1.0 || <2", "1.2.0").is_err());
    }
}
