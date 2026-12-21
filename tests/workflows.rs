use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Output},
};

fn call(work: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_deguenv"));
    command
        .current_dir(work)
        .env("PATH", work)
        .env("LOCALAPPDATA", work.join("local"))
        .env("XDG_DATA_HOME", work.join("local"))
        .args(["--data-dir", "data", "--no-tui"])
        .args(args);
    let output = command.output().expect("launch deguenv");
    assert!(
        output.status.success(),
        "args={args:?}\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn json_output(work: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&call(work, args).stdout).expect("valid JSON stdout")
}

#[test]
fn demo_plan_and_dry_run_do_not_create_real_transactions() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path();
    let plan = json_output(path, &["--demo", "--plan", "--json", "--same-major"]);
    let plan = plan.as_array().unwrap();
    assert!(plan.iter().any(|entry| entry["tool"]["id"] == "git"));
    assert!(
        plan.iter()
            .all(|entry| entry["tool"]["id"] != "claude" && entry["tool"]["id"] != "cargo:ripgrep")
    );
    let session = json_output(
        path,
        &["--demo", "--update-all", "--yes", "--dry-run", "--json"],
    );
    assert_eq!(session["status"], "dry-run");
    assert!(
        session["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["status"] == "dry-run")
    );
    assert_eq!(json_output(path, &["--transactions", "--json"]), json!([]));
    assert_eq!(
        json_output(path, &["--demo", "--transactions", "--json"]),
        json!([])
    );
    assert_eq!(json_output(path, &["--history", "--json"]), json!([]));
    std::fs::write(path.join("data/demo/unselected.json"), r#"["git"]"#).unwrap();
    let plan = json_output(path, &["--demo", "--plan", "--json"]);
    assert!(
        plan.as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["tool"]["id"] != "git")
    );
    let plan = json_output(path, &["--demo", "--update-all", "--json"]);
    assert!(
        plan.as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["tool"]["id"] == "git")
    );
}

#[test]
fn demo_docker_plan_and_update_emit_valid_json() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path();
    let plan = json_output(
        path,
        &["--demo", "--docker-update", "erp-api-1", "--plan", "--json"],
    );
    let plan = plan.as_array().unwrap();
    assert_eq!(plan.len(), 1);
    let steps = plan[0]["steps"].as_array().unwrap();
    assert!(
        steps
            .iter()
            .any(|step| step.as_str().is_some_and(|s| s.contains("compose"))),
        "expected demo compose preview steps, got {steps:?}"
    );
    let session = json_output(
        path,
        &["--demo", "--docker-update", "erp-api-1", "--yes", "--json"],
    );
    assert_eq!(session["kind"], "docker");
    assert_eq!(session["status"], "updated");
    assert_eq!(session["tools"][0]["toolId"], "docker:erp-api-1");
}

#[cfg(windows)]
#[test]
fn custom_update_verifies_and_rolls_back_using_windows_scripts() {
    use std::fs;
    let work = tempfile::Builder::new()
        .prefix("deguenv ")
        .tempdir()
        .unwrap();
    let path = work.path();
    fs::write(path.join("version.txt"), "1.2.0\r\n").unwrap();
    fs::write(
        path.join("version.cmd"),
        "@echo off\r\ntype \"%~dp0version.txt\"\r\n",
    )
    .unwrap();
    fs::write(path.join("latest.cmd"), "@echo off\r\necho 1.2.1\r\n").unwrap();
    fs::write(
        path.join("install.cmd"),
        "@echo off\r\n>\"%~dp0version.txt\" echo %~1\r\n",
    )
    .unwrap();
    let config = json!({
        "providers": [],
        "includeNpm": false,
        "customTools": [{
            "id": "fixture",
            "name": "Fixture",
            "command": path.join("version.cmd"),
            "latestCommand": [path.join("latest.cmd")],
            "updateCommand": [path.join("install.cmd"), "1.2.1"],
            "pinCommand": [path.join("install.cmd"), "{version}"],
            "rollbackCommand": [path.join("install.cmd"), "{version}"]
        }]
    });
    fs::write(
        path.join("config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let check = json_output(
        path,
        &["--config", "config.json", "--check", "--yes", "--json"],
    );
    assert_eq!(check[0]["status"], "outdated");
    assert_eq!(
        fs::read_to_string(path.join("version.txt")).unwrap().trim(),
        "1.2.0"
    );
    let update = json_output(path, &["--config", "config.json", "--yes", "--json"]);
    assert_eq!(update["tools"][0]["status"], "updated");
    assert_eq!(update["tools"][0]["after"], "1.2.1");
    let rollback = json_output(
        path,
        &["--config", "config.json", "--rollback", "fixture", "--json"],
    );
    assert_eq!(rollback[0]["target"], "1.2.0");
    assert_eq!(
        fs::read_to_string(path.join("version.txt")).unwrap().trim(),
        "1.2.1"
    );
    let rollback = json_output(
        path,
        &[
            "--config",
            "config.json",
            "--rollback",
            "fixture",
            "--yes",
            "--json",
        ],
    );
    assert_eq!(rollback["tools"][0]["after"], "1.2.0");
    let journal = json_output(path, &["--transactions", "--json"]);
    assert_eq!(journal[0]["action"], "rollback");
    assert_eq!(journal[1]["action"], "update");
}

#[test]
fn doctor_evaluates_project_runtime_requirements_in_demo_mode() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path();
    std::fs::write(
        path.join(".deguenv.json"),
        r#"{"runtimes":{"rust":">=1.89.0","node":">=20.0.0"}}"#,
    )
    .unwrap();
    let report = json_output(path, &["--demo", "--doctor", "--json"]);
    assert_eq!(report["ok"], true);
    assert_eq!(report["checks"].as_array().unwrap().len(), 2);

    // Unsatisfied requirement returns exit code 1
    std::fs::write(
        path.join(".deguenv.json"),
        r#"{"runtimes":{"rust":">=99.0.0"}}"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_deguenv"))
        .current_dir(path)
        .env("PATH", path)
        .env("LOCALAPPDATA", path.join("local"))
        .env("XDG_DATA_HOME", path.join("local"))
        .args([
            "--data-dir",
            "data",
            "--no-tui",
            "--demo",
            "--doctor",
            "--json",
        ])
        .output()
        .expect("launch deguenv --doctor");
    assert_eq!(output.status.code(), Some(1));
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["ok"], false);
}
