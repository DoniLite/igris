//! Lexical path handling shared by domain rules. Nothing here touches the
//! file system.

/// Normalizes a path lexically: forward slashes, no `.` or `..` segments.
pub fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => match parts.last() {
                Some(last) if *last != ".." && !last.ends_with(':') => {
                    parts.pop();
                }
                Some(last) if last.ends_with(':') => {}
                _ if absolute => {}
                _ => parts.push(".."),
            },
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Returns true when `candidate` is `base` or lies below it, comparing
/// normalized segments without case.
pub fn is_within(base: &str, candidate: &str) -> bool {
    let base = normalize(base).to_lowercase();
    let candidate = normalize(candidate).to_lowercase();
    candidate == base
        || candidate
            .strip_prefix(&base)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_below_its_base_is_within() {
        assert!(is_within(
            "C:/Projects/Gurren/app",
            "C:/Projects/Gurren/app/src/main.rs"
        ));
    }

    #[test]
    fn the_base_itself_is_within() {
        assert!(is_within(
            "C:/Projects/Gurren/app",
            r"C:\Projects\Gurren\app"
        ));
    }

    #[test]
    fn a_sibling_sharing_a_name_prefix_is_not_within() {
        assert!(!is_within(
            "C:/Projects/Gurren/app",
            "C:/Projects/Gurren/app-legacy/x.rs"
        ));
    }

    #[test]
    fn containment_ignores_case() {
        assert!(is_within(
            "C:/Projects/Gurren/app",
            "c:/projects/gurren/APP/x.rs"
        ));
    }

    #[test]
    fn parent_segments_are_resolved_before_comparing() {
        assert!(!is_within(
            "C:/Projects/Gurren/app",
            "C:/Projects/Gurren/app/../../OBAAS/x.rs"
        ));
    }
}
