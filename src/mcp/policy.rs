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
    fn low_memory_restricts_only_minimized_writes() {
        assert!(background_write_allowed(false, true, true));
        assert!(background_write_allowed(true, false, true));
        assert!(background_write_allowed(true, true, false));
        assert!(!background_write_allowed(true, true, true));
    }

    #[test]
    fn import_accepts_only_our_gateway() {
        let code = format!("rs_{}", "a".repeat(32));
        let url = format!("{OWNED_GATEWAY_ORIGIN}/api/mcp/{code}");
        assert_eq!(imported_gateway_code(&url), Some(code.as_str()));
        assert_eq!(imported_gateway_code(&code), Some(code.as_str()));
        assert!(imported_gateway_code(&format!("{url}?x=1")).is_none());
        assert!(imported_gateway_code(&format!("https://other.example/api/mcp/{code}")).is_none());
        assert!(imported_gateway_code("https://rustudio-seven.vercel.app.evil/api/mcp/abc").is_none());
    }

    #[test]
    fn custom_origin_validation() {
        for url in [OWNED_GATEWAY_ORIGIN, "https://mcp.example.com", "https://mcp.example.com/"] {
            assert!(valid_gateway_origin(url));
        }
        for url in ["", "http://mcp.example.com", "https://user@mcp.example.com", "https://mcp.example.com/api/mcp",
            "https://mcp.example.com?foo=1", "https://mcp.example.com#fragment", "https://127.0.0.1",
            "https://mcp.example.com:443", "https://localhost", "https://-bad.example.com"] {
            assert!(!valid_gateway_origin(url));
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

pub fn background_write_allowed(suspended: bool, write: bool, low_memory: bool) -> bool {
    !(suspended && write && low_memory)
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

pub const OWNED_GATEWAY_ORIGIN: &str = "https://rustudio-seven.vercel.app";

/// Accept only an exact URL on our gateway, or an existing private code.
pub fn imported_gateway_code(input: &str) -> Option<&str> {
    let input = input.trim();
    let prefix = "https://rustudio-seven.vercel.app/api/mcp/";
    let key = input.strip_prefix(prefix).unwrap_or(input);
    valid_code(key).then_some(key)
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

/// Only a bare HTTPS DNS origin may receive a gateway registration.
pub fn valid_gateway_origin(s: &str) -> bool {
    let Some(host) = s.strip_prefix("https://") else { return false; };
    let host = host.strip_suffix('/').unwrap_or(host);
    if host.len() > 253 || !host.contains('.') { return false; }
    if !host.rsplit('.').next().is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic())) {
        return false;
    }
    host.split('.').all(|label| (1..=63).contains(&label.len())
        && !label.starts_with('-') && !label.ends_with('-')
        && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}
