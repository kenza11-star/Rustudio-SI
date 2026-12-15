//! Scheduling rules shared by HTTP and the native relay.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_free_operations_are_opt_in() {
        assert!(headless("get_tree"));
        assert!(headless("set_source"));
        for name in [
            "screenshot",
            "inspect_pixel",
            "send_input",
            "open_place",
            "ui_action",
            "run_luau",
            "unknown",
        ] {
            assert!(!headless(name));
        }
    }
    #[test]
    fn stale_mutations_and_cross_project_reads_are_rejected() {
        assert!(valid_stamp((1, 9), (1, 9), true));
        assert!(!valid_stamp((1, 9), (1, 10), true));
        assert!(!valid_stamp((1, 9), (2, 9), false));
        assert!(valid_stamp((1, 9), (1, 10), false));
    }
    #[test]
    fn persistent_replay_is_read_only_and_needs_a_matching_project() {
        for tool in [
            "set_source",
            "set_properties",
            "run_luau",
            "delete_instances",
            "undo",
            "future",
        ] {
            assert!(!recoverable(tool, Some("a"), Some("a")));
        }
        assert!(!recoverable("get_tree", None, None));
        assert!(!recoverable("get_tree", Some("a"), Some("b")));
        assert!(recoverable("get_tree", Some("a"), Some("a")));
    }
    #[test]
    fn gateway_origin_must_be_a_bare_https_dns_origin() {
        for origin in ["https://rustudio-seven.vercel.app", "https://mcp.example.com", "https://mcp.example.com/"] {
            assert!(valid_gateway_origin(origin), "{origin}");
        }
        for origin in ["", "http://example.com", "https://example.com/api/mcp",
            "https://user@example.com", "https://example.com?x=1",
            "https://example.com#fragment", "https://example.com:443",
            "https://127.0.0.1", "https://localhost", "https://-bad.example.com",
            "https://example.com//", "https://example.com\\evil", "https://example.com\n"] {
            assert!(!valid_gateway_origin(origin), "{origin}");
        }
    }

    #[test]
    fn strict_gateway_inputs() {
        assert!(valid_code(&"Z_2-".repeat(8)));
        assert!(!valid_code("abc"));
        assert!(!valid_code(&"/".repeat(50)));
        assert!(valid_endpoint("https://alpha-1.loca.lt"));
        assert!(!valid_endpoint("https://a.loca.lt.evil"));
        assert!(!valid_endpoint("https://evil@a.loca.lt"));
        assert!(!valid_endpoint("http://a.loca.lt"));
    }
}

pub fn valid_stamp(admitted: (u64, u64), current: (u64, u64), write: bool) -> bool {
    admitted.0 == current.0 && (!write || admitted.1 == current.1)
}

pub fn headless(tool: &str) -> bool {
    matches!(
        tool,
        "session_info"
            | "get_tree"
            | "get_properties"
            | "get_source"
            | "grep_scripts"
            | "read_output"
            | "team_create_status"
            | "team_create_wait"
            | "get_selection"
            | "set_part_position"
            | "set_part_orientation"
            | "set_part_size"
            | "set_properties"
            | "set_source"
            | "create_instance"
            | "clone_instance"
            | "move_instance"
            | "delete_instances"
    )
}

pub fn recoverable(tool: &str, saved: Option<&str>, current: Option<&str>) -> bool {
    saved.is_some()
        && saved == current
        && matches!(tool, "get_tree" | "get_properties" | "get_source")
}

pub fn valid_code(s: &str) -> bool {
    (32..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn valid_endpoint(s: &str) -> bool {
    let Some(host) = s.strip_prefix("https://") else {
        return false;
    };
    let Some(label) = host
        .strip_suffix(".loca.lt")
        .or_else(|| host.strip_suffix(".localtunnel.me"))
    else {
        return false;
    };
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A custom gateway receives the private registration code and a per-tunnel
/// token. Accept only a bare HTTPS DNS origin, never URL credentials or paths.
pub fn valid_gateway_origin(s: &str) -> bool {
    let Some(host) = s.strip_prefix("https://") else { return false; };
    let host = host.strip_suffix('/').unwrap_or(host);
    if host.len() > 253 || !host.contains('.') { return false; }
    let Some(tld) = host.rsplit('.').next() else { return false; };
    if !tld.bytes().any(|b| b.is_ascii_alphabetic()) { return false; }
    host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}
