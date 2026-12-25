//! Whether two nodes are close enough in version to work together
//! (spec 0020): same major, and for 0.x minors at most one apart.

/// The header every peer request and answer carries.
pub const HEADER: &str = "igris-version";

/// A release version; patch and any suffix are ignored when comparing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// Reads `MAJOR.MINOR.PATCH`, ignoring a `-pre` or `+build` suffix.
pub fn parse(text: &str) -> Option<Version> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| {
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<u64>().ok())
            .flatten()
    });
    let version = Version {
        major: parts.next()??,
        minor: parts.next()??,
        patch: parts.next()??,
    };
    parts.next().is_none().then_some(version)
}

/// What a peer that says nothing runs at most, and compares as.
const UNSAID: Version = Version {
    major: 0,
    minor: 1,
    patch: 0,
};

/// What a node too far away must do: `peer` names the node to update
/// (None: this node), `to` the lowest version that works with the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub update_peer: bool,
    pub to: Version,
}

/// The gap between this node and a peer that said `remote` (None: it said
/// nothing, so it runs 0.1.2 or earlier); None when they work together.
pub fn gap(local: Version, remote: Option<Version>) -> Option<Gap> {
    let remote = remote.unwrap_or(UNSAID);
    let (older, newer) = if (remote.major, remote.minor) < (local.major, local.minor) {
        (remote, local)
    } else {
        (local, remote)
    };
    let together =
        older.major == newer.major && (newer.major > 0 || newer.minor - older.minor <= 1);
    if together {
        return None;
    }
    let to = if older.major == newer.major {
        Version {
            major: newer.major,
            minor: newer.minor - 1,
            patch: 0,
        }
    } else {
        Version {
            major: newer.major,
            minor: 0,
            patch: 0,
        }
    };
    Some(Gap {
        update_peer: older == remote,
        to,
    })
}

/// The message for a peer too far from this node, naming who updates to
/// what; None when they work together.
pub fn refusal(peer: &str, local: &str, remote: Option<&str>) -> Option<String> {
    let said = remote.and_then(parse);
    let gap = gap(parse(local)?, said)?;
    let runs = match (said, remote) {
        (Some(_), Some(text)) => text.to_owned(),
        _ => "0.1.2 or earlier".to_owned(),
    };
    let Version {
        major,
        minor,
        patch,
    } = gap.to;
    let action = if gap.update_peer {
        format!("update {peer} to {major}.{minor}.{patch} or later (`igris update` on {peer})")
    } else {
        format!("update this node to {major}.{minor}.{patch} or later (`igris update`)")
    };
    Some(format!(
        "peer {peer} runs {runs} and this node runs {local}: {action}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        parse(text).expect(text)
    }

    #[test]
    fn versions_are_read_without_their_suffix() {
        assert_eq!(
            v("0.2.1"),
            Version {
                major: 0,
                minor: 2,
                patch: 1
            }
        );
        assert_eq!(v("1.4.0-rc.1"), v("1.4.0"));
        assert_eq!(v("0.3.0+abc"), v("0.3.0"));
        for bad in ["", "0.2", "a.b.c", "0.2.x", "1.2.3.4", " 0.1.0"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn zero_versions_work_one_minor_apart() {
        assert_eq!(gap(v("0.2.0"), Some(v("0.2.9"))), None);
        assert_eq!(gap(v("0.2.0"), Some(v("0.1.0"))), None);
        assert_eq!(gap(v("0.2.5"), Some(v("0.3.0"))), None);
        assert_eq!(
            gap(v("0.3.0"), Some(v("0.1.4"))),
            Some(Gap {
                update_peer: true,
                to: v("0.2.0")
            })
        );
        assert_eq!(
            gap(v("0.1.0"), Some(v("0.4.2"))),
            Some(Gap {
                update_peer: false,
                to: v("0.3.0")
            })
        );
    }

    #[test]
    fn from_one_on_the_major_decides() {
        assert_eq!(gap(v("1.0.0"), Some(v("1.9.0"))), None);
        assert_eq!(
            gap(v("2.1.0"), Some(v("1.9.0"))),
            Some(Gap {
                update_peer: true,
                to: v("2.0.0")
            })
        );
        assert_eq!(
            gap(v("0.9.0"), Some(v("1.0.0"))),
            Some(Gap {
                update_peer: false,
                to: v("1.0.0")
            })
        );
    }

    #[test]
    fn a_peer_that_says_nothing_counts_as_zero_one() {
        assert_eq!(gap(v("0.2.0"), None), None);
        assert_eq!(
            gap(v("0.3.0"), None),
            Some(Gap {
                update_peer: true,
                to: v("0.2.0")
            })
        );
    }

    #[test]
    fn the_refusal_names_the_node_and_the_version() {
        assert_eq!(
            refusal("vps", "0.3.0", Some("0.1.0")).as_deref(),
            Some(
                "peer vps runs 0.1.0 and this node runs 0.3.0: update vps to 0.2.0 or later (`igris update` on vps)"
            )
        );
        assert_eq!(
            refusal("vps", "0.1.0", Some("0.3.1")).as_deref(),
            Some(
                "peer vps runs 0.3.1 and this node runs 0.1.0: update this node to 0.2.0 or later (`igris update`)"
            )
        );
        assert_eq!(
            refusal("vps", "0.3.0", None).as_deref(),
            Some(
                "peer vps runs 0.1.2 or earlier and this node runs 0.3.0: update vps to 0.2.0 or later (`igris update` on vps)"
            )
        );
        assert_eq!(refusal("vps", "0.3.0", Some("0.2.7")), None);
        // A version that cannot be read is treated as saying nothing.
        assert!(refusal("vps", "0.3.0", Some("junk")).is_some());
    }
}
