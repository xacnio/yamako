//! Lenient version comparison for app versions ("20.14.43"), release tags
//! ("v1.24.1", "1.18.0-dev.6") and anything else people put in version names.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Num(u64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    release: Vec<u64>,
    /// Pre-release identifiers after `-` (e.g. `dev.6`). Empty for stable.
    pre: Vec<Part>,
}

impl Version {
    pub fn parse(s: &str) -> Version {
        let s = s.trim().trim_start_matches(['v', 'V']);
        // Drop build metadata.
        let s = s.split('+').next().unwrap_or("");
        let (rel, pre) = match s.split_once('-') {
            Some((r, p)) => (r, Some(p)),
            None => (s, None),
        };
        let release = rel
            .split('.')
            .map(|p| {
                let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
                digits.parse().unwrap_or(0)
            })
            .collect();
        let pre = pre
            .map(|p| {
                p.split(['.', '-'])
                    .filter(|x| !x.is_empty())
                    .map(|x| match x.parse() {
                        Ok(n) => Part::Num(n),
                        Err(_) => Part::Text(x.to_ascii_lowercase()),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Version { release, pre }
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.release.len().max(other.release.len());
        for i in 0..n {
            let a = self.release.get(i).copied().unwrap_or(0);
            let b = other.release.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        // A stable release is newer than any pre-release of the same version.
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        for (a, b) in self.pre.iter().zip(&other.pre) {
            let o = match (a, b) {
                (Part::Num(x), Part::Num(y)) => x.cmp(y),
                (Part::Num(_), Part::Text(_)) => Ordering::Less,
                (Part::Text(_), Part::Num(_)) => Ordering::Greater,
                (Part::Text(x), Part::Text(y)) => x.cmp(y),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        self.pre.len().cmp(&other.pre.len())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `true` when `candidate` is strictly newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    Version::parse(candidate) > Version::parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions() {
        assert!(is_newer("v1.24.1", "1.24.0"));
        assert!(is_newer("1.24.0", "1.24.0-dev.6"));
        assert!(is_newer("1.18.0-dev.10", "1.18.0-dev.6"));
        assert!(!is_newer("1.18.0-dev.6", "1.18.0"));
        assert!(is_newer("20.14.43", "20.13.41"));
        assert!(!is_newer("1.0", "1.0.0"));
        assert!(is_newer("1.0.1", "1.0"));
    }
}
