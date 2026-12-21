//! The assistant surface is local-only by construction: the source of the MCP module and of the
//! application-side tool code uses no network API, no loopback address and no fixed port.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn sources() -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root.join("mcp"), &mut files);
    files.push(root.join("app").join("mcp.rs"));
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("read source");
            (path, text)
        })
        .collect()
}

#[test]
fn the_assistant_bridge_and_tools_contain_no_network_api_loopback_address_or_fixed_port() {
    let forbidden = [
        "std::net",
        "TcpListener",
        "TcpStream",
        "UdpSocket",
        "TcpStream",
        "27470",
        "http://",
        "https://",
        "127.0.0.1",
        "bind(",
        "listen(",
        "SocketAddr",
        "reqwest",
        "hyper",
        "ureq",
    ];
    let sources = sources();
    assert!(
        sources.len() >= 4,
        "expected the mcp module files and app/mcp.rs, found {}",
        sources.len()
    );
    let mut found = Vec::new();
    for (path, text) in &sources {
        for needle in forbidden {
            if text.contains(needle) {
                found.push(format!("{}: {needle}", path.display()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "network-shaped code in the local-only assistant surface:\n  {}",
        found.join("\n  ")
    );
}

#[test]
fn the_assistant_surface_uses_the_existing_control_channel_and_no_new_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = root.join("../..");
    let forbidden_crates = [
        "tokio-tungstenite",
        "tungstenite",
        "hyper",
        "reqwest",
        "axum",
        "warp",
        "actix-web",
        "tiny_http",
        "rouille",
        "ureq",
        "h2",
        "rustls",
        "native-tls",
    ];
    for manifest in [root.join("Cargo.toml"), repo.join("Cargo.toml")] {
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|error| panic!("read {}: {error}", manifest.display()));
        for crate_name in forbidden_crates {
            assert!(
                !text.contains(crate_name),
                "unexpected network crate {crate_name} in {}",
                manifest.display()
            );
        }
    }
    let lock = std::fs::read_to_string(repo.join("Cargo.lock")).expect("workspace Cargo.lock");
    let package_lines: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \""))
        .filter_map(|line| line.strip_suffix('"'))
        .collect();
    for crate_name in forbidden_crates {
        assert!(
            !package_lines.contains(&crate_name),
            "unexpected network crate {crate_name} resolved in workspace Cargo.lock"
        );
    }
    let sources = sources();
    let names: Vec<&str> = sources
        .iter()
        .filter_map(|(path, _)| path.file_name().and_then(|name| name.to_str()))
        .collect();
    for expected in ["mod.rs", "bridge.rs", "schema.rs", "governor.rs", "mcp.rs"] {
        assert!(
            names.contains(&expected),
            "the network scan missed {expected}: {names:?}"
        );
    }
    let combined: String = sources.iter().map(|(_, text)| text.as_str()).collect();
    assert!(
        combined.contains("crate::ipc"),
        "the bridge must use the existing control channel"
    );
    assert!(
        combined.contains("McpOp"),
        "tool operations cross the control channel"
    );
    let mcp_schema = std::fs::read_to_string(root.join("src/mcp/schema.rs")).expect("schema.rs");
    assert!(
        !mcp_schema.contains("std::net"),
        "the MCP schema uses no network API"
    );
}
