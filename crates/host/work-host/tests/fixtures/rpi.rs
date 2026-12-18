//! Runtime bootstrap fixture. Never invokes a model or reads a user's config.
use std::io::{self, BufRead, Write};

fn main() {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let mode = std::env::var("RPI_SETUP_FIXTURE_MODE").unwrap_or_default();
    if let Some(marker) = std::env::var_os("RPI_SETUP_WEB_PROMPTS_MARKER")
        && arguments.iter().any(|arg| arg == "--webserver=desktop")
    {
        let port = arguments.iter().position(|arg| arg == "--port").unwrap();
        let port = arguments[port + 1].parse::<u16>().unwrap();
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
        let mut launches = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(marker)
            .unwrap();
        assert!(std::env::var_os("RPI_WEB_DESKTOP_PASSWORD_DIGEST").is_some());
        let allowed = std::env::var("RPI_WEB_DESKTOP_ALLOW_PROMPTS").as_deref() == Ok("1");
        writeln!(launches, "{allowed}").unwrap();
        println!("RPI_WEB_ATTACHED_READY {}", listener.local_addr().unwrap());
        io::stdout().flush().unwrap();
        for _ in io::stdin().lock().lines() {}
        return;
    }
    if arguments.iter().any(|argument| argument == "--version") {
        if mode == "version-hang" {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        println!(
            "{}",
            if mode == "invalid-version" {
                "unrelated-tool 1.2.3"
            } else {
                "rpi 0.24.0"
            }
        );
        return;
    }
    assert!(
        arguments
            .windows(2)
            .any(|arguments| arguments == ["--mode", "rpc"])
    );
    assert!(
        arguments
            .iter()
            .any(|argument| argument == "--no-extensions")
    );
    assert_eq!(std::env::var("RPI_OFFLINE").as_deref(), Ok("1"));
    let directory = std::env::current_dir().unwrap();
    let coding_agent_dir =
        std::fs::canonicalize(std::env::var_os("RPI_CODING_AGENT_DIR").unwrap()).unwrap();
    assert_eq!(
        coding_agent_dir,
        std::fs::canonicalize(directory.join("agent")).unwrap()
    );
    assert!(directory.join("agent/models.json").is_file());
    if let Ok(marker) = std::env::var("RPI_SETUP_FIXTURE_MARKER") {
        std::fs::write(marker, directory.to_string_lossy().as_bytes()).unwrap();
    }
    if mode == "rpc-hang" {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    if mode == "invalid-rpc" {
        println!(r#"{{"type":"ready","protocol":"other","supportedCommands":[]}}"#);
    } else {
        println!(
            r#"{{"type":"ready","protocol":"rpi","supportedCommands":["prompt","get_state"]}}"#
        );
    }
    io::stdout().flush().unwrap();
    for _ in io::stdin().lock().lines() {}
}
