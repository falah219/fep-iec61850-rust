//! Checks that the three places a Studio command is written stay in step: its
//! definition in `src-tauri/src/commands.rs`, its registration in
//! `src-tauri/src/main.rs`, and its entry in the frontend's
//! `dist/tauri-bridge.js`.
//!
//! The UI calls the backend positionally, Wails-style, and the bridge names
//! those arguments for Tauri's IPC. A renamed parameter or a command that was
//! added but never registered produces a runtime error the compiler cannot
//! see, so it is checked here instead. The test reads the files as text, which
//! keeps it free of the webview libraries the Tauri crate needs to build.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn studio_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(relative: &str) -> String {
    let path = studio_dir().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `default_name` becomes `defaultName`, as Tauri converts argument keys.
fn camel(s: &str) -> String {
    let mut parts = s.split('_');
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let mut chars = p.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// Every `#[tauri::command]`, with its arguments in order; the state handle is
/// not an argument the frontend sends.
fn commands() -> BTreeMap<String, Vec<String>> {
    let src = read("src-tauri/src/commands.rs");
    let mut out = BTreeMap::new();
    let mut lines = src.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim() != "#[tauri::command]" {
            continue;
        }
        // A signature may wrap over several lines; read until the
        // parameter list's own parenthesis closes.
        let mut sig = String::new();
        let mut depth = 0i32;
        let mut started = false;
        'signature: for next in lines.by_ref() {
            for c in next.chars() {
                sig.push(c);
                match c {
                    '(' => {
                        depth += 1;
                        started = true;
                    }
                    ')' => {
                        depth -= 1;
                        if started && depth == 0 {
                            break 'signature;
                        }
                    }
                    _ => {}
                }
            }
        }
        let name = sig
            .split("fn ")
            .nth(1)
            .and_then(|s| s.split('(').next())
            .expect("a command's name")
            .trim()
            .to_string();
        let params = sig
            .split_once('(')
            .and_then(|(_, rest)| rest.rsplit_once(')'))
            .map(|(params, _)| params.to_string())
            .unwrap_or_default();
        let args = params
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.starts_with("app:"))
            .map(|p| camel(p.split(':').next().unwrap_or_default().trim()))
            .collect();
        out.insert(name, args);
    }
    out
}

/// The commands listed in `generate_handler!`.
fn registered() -> BTreeSet<String> {
    read("src-tauri/src/main.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("commands::"))
        .map(|l| l.trim_end_matches(',').to_string())
        .collect()
}

/// The frontend's table: UI method → command plus its argument names.
fn bridged() -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for line in read("dist/tauri-bridge.js").lines() {
        let line = line.trim();
        let Some((method, rest)) = line.split_once(": [") else {
            continue;
        };
        if !method.chars().all(|c| c.is_ascii_alphanumeric()) || method.is_empty() {
            continue;
        }
        let Some((inside, _)) = rest.split_once(']') else {
            continue;
        };
        let entries: Vec<String> = inside
            .split(',')
            .map(|p| p.trim().trim_matches('\'').to_string())
            .filter(|p| !p.is_empty())
            .collect();
        if !entries.is_empty() {
            out.insert(method.to_string(), entries);
        }
    }
    out
}

#[test]
fn every_command_is_defined_registered_and_bridged() {
    let commands = commands();
    let registered = registered();
    let bridged = bridged();
    assert!(
        commands.len() > 40,
        "the command list failed to parse: {} found",
        commands.len()
    );

    let defined: BTreeSet<String> = commands.keys().cloned().collect();
    assert_eq!(
        defined.difference(&registered).cloned().collect::<Vec<_>>(),
        Vec::<String>::new(),
        "defined but missing from generate_handler! in main.rs"
    );
    assert_eq!(
        registered.difference(&defined).cloned().collect::<Vec<_>>(),
        Vec::<String>::new(),
        "registered in main.rs but not defined"
    );

    let reached: BTreeSet<String> = bridged.values().map(|s| s[0].clone()).collect();
    assert_eq!(
        defined.difference(&reached).cloned().collect::<Vec<_>>(),
        Vec::<String>::new(),
        "no frontend method reaches these commands"
    );
}

#[test]
fn every_bridged_call_matches_its_command_signature() {
    let commands = commands();
    for (method, spec) in bridged() {
        let (command, names) = spec.split_first().expect("a command name");
        let expected = commands
            .get(command)
            .unwrap_or_else(|| panic!("{method} calls {command:?}, which is not a command"));
        assert_eq!(
            names,
            expected.as_slice(),
            "{method} → {command}: the bridge sends these argument names, \
             the command expects the others"
        );
    }
}

#[test]
fn the_frontend_only_calls_methods_the_bridge_provides() {
    let bridged = bridged();
    let ui = read("dist/app.js") + &read("dist/hmi.js");
    // `call('Name'`, `tryCall('Name'` and `api().Name(`.
    let sites = regex::Regex::new(r"(?:\btryCall|\bcall)\('([A-Za-z]+)'|api\(\)\.([A-Za-z]+)")
        .expect("a valid pattern");
    let called: BTreeSet<String> = sites
        .captures_iter(&ui)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str().to_string())
        .collect();
    assert!(
        called.len() > 30,
        "the UI's call sites failed to parse: {called:?}"
    );
    let missing: Vec<&String> = called
        .iter()
        .filter(|c| !bridged.contains_key(*c))
        .collect();
    assert!(
        missing.is_empty(),
        "the UI calls these, but the bridge does not provide them: {missing:?}"
    );
}

#[test]
fn the_frontend_loads_the_bridge_before_the_app() {
    let html = read("dist/index.html");
    let bridge = html
        .find("tauri-bridge.js")
        .expect("index.html loads the bridge");
    let app = html
        .find("src=\"app.js\"")
        .expect("index.html loads app.js");
    assert!(
        bridge < app,
        "the bridge must install the globals app.js waits for"
    );
}

#[test]
fn every_event_the_frontend_listens_for_is_emitted_by_the_backend() {
    let ui = read("dist/app.js") + &read("dist/hmi.js");
    let mut listened: BTreeSet<String> = BTreeSet::new();
    for (i, _) in ui.match_indices("onEvent('") {
        let rest = &ui[i + 9..];
        if let Some((name, _)) = rest.split_once('\'') {
            listened.insert(name.to_string());
        }
    }
    assert!(!listened.is_empty(), "the UI subscribes to events");

    // The names the backend emits, taken from its own source.
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let calls = regex::Regex::new(r#"\.emit\(\s*"([a-z-]+)""#).expect("a valid pattern");
    let mut emitted: BTreeSet<String> = BTreeSet::new();
    for file in std::fs::read_dir(&core).expect("the core sources") {
        let text = std::fs::read_to_string(file.expect("an entry").path()).unwrap_or_default();
        for c in calls.captures_iter(&text) {
            emitted.insert(c[1].to_string());
        }
    }
    let missing: Vec<&String> = listened.difference(&emitted).collect();
    assert!(
        missing.is_empty(),
        "the UI waits for events nothing emits: {missing:?} (emitted: {emitted:?})"
    );
}
