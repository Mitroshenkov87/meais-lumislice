use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(
    child: &mut impl Write,
    reader: &mut impl BufRead,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    writeln!(
        child,
        "{}",
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    )
    .unwrap();
    child.flush().unwrap();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "MCP server closed stdout");
        let response: Value = serde_json::from_str(line.trim()).unwrap();
        if response.get("id").is_none() {
            continue;
        }
        assert_eq!(response["id"], id);
        assert!(response.get("error").is_none(), "{response}");
        return response["result"].clone();
    }
}

fn call(
    child: &mut impl Write,
    reader: &mut impl BufRead,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let result = request(
        child,
        reader,
        id,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    );
    assert_eq!(result["isError"], false, "{result}");
    let content = result["structuredContent"].clone();
    if let Some(operation_id) = content["operation_id"].as_str() {
        let waited = request(
            child,
            reader,
            id + 10_000,
            "tools/call",
            json!({"name": "operation.wait", "arguments": {"operation_id": operation_id, "timeout_ms": 60000}}),
        );
        assert_eq!(waited["isError"], false, "{waited}");
        return waited["structuredContent"].clone();
    }
    content
}

#[test]
fn real_mcp_client_slices_exports_saves_and_reopens_a_project() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("lumislice-mcp-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let exported = directory.join("cube.ctb");
    let project = directory.join("cube.lmsproj");
    let cube = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/cube.stl")
        .canonicalize()
        .unwrap();

    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_lumislice"))
            .args(["mcp", "--backend", "headless"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut input = child.0.stdin.take().unwrap();
    let mut output = BufReader::new(child.0.stdout.take().unwrap());
    let initialized = request(&mut input, &mut output, 1, "initialize", json!({}));
    assert_eq!(initialized["serverInfo"]["name"], "MEAIS Lumislice");
    let tools = request(&mut input, &mut output, 2, "tools/list", json!({}));
    let expected_tools: Vec<_> = lumislice_control::tool_specs()
        .into_iter()
        .filter(|tool| !tool.name.starts_with("gui."))
        .collect();
    assert_eq!(
        tools["tools"],
        serde_json::to_value(expected_tools).unwrap(),
        "MCP discovery must expose every headless registry operation and schema"
    );
    let resources = request(&mut input, &mut output, 20_000, "resources/list", json!({}));
    assert_eq!(
        resources["resources"][0]["uri"],
        lumislice_control::STATE_URI
    );

    let imported = call(
        &mut input,
        &mut output,
        3,
        "model.import",
        json!({"path": cube}),
    );
    let model_id = imported["result"]["model_id"].as_u64().unwrap();
    let settings = call(&mut input, &mut output, 4, "settings.get", json!({}));
    let mut print_settings = settings["result"]["settings"].clone();
    print_settings["layer_height_mm"] = json!(0.25);
    print_settings["bottom_layers"] = json!(1);
    call(
        &mut input,
        &mut output,
        5,
        "settings.update",
        json!({"settings": print_settings, "expected_revision": 1}),
    );
    call(
        &mut input,
        &mut output,
        6,
        "model.transform",
        json!({"model_id": model_id, "position_mm": [30.0, 30.0, 0.0], "expected_revision": 2}),
    );
    call(
        &mut input,
        &mut output,
        7,
        "supports.auto",
        json!({"model_id": model_id, "level": "light", "expected_revision": 3}),
    );
    let sliced = call(
        &mut input,
        &mut output,
        8,
        "job.slice",
        json!({"scope": "all", "expected_revision": 4}),
    );
    assert_eq!(sliced["result"]["format_layers"], 40);
    let estimate = call(&mut input, &mut output, 9, "job.estimate", json!({}));
    assert_eq!(estimate["result"]["layer_count"], 40);
    call(
        &mut input,
        &mut output,
        10,
        "job.export",
        json!({"path": exported, "format": "ctb", "expected_job_revision": sliced["result"]["job_revision"]}),
    );
    assert!(exported.is_file());
    let inspected = lumislice_fileformats::inspect::read_path(&exported).unwrap();
    assert_eq!(inspected.job.layers.len(), 40);
    call(
        &mut input,
        &mut output,
        11,
        "project.save_as",
        json!({"path": project}),
    );
    assert!(project.is_file());
    drop(input);
    drop(child);

    let mut reopened = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_lumislice"))
            .args(["mcp", "--backend", "headless", "--project"])
            .arg(&project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut input = reopened.0.stdin.take().unwrap();
    let mut output = BufReader::new(reopened.0.stdout.take().unwrap());
    let state = call(&mut input, &mut output, 1, "project.get_state", json!({}));
    assert_eq!(state["result"]["models"].as_array().unwrap().len(), 1);
    assert_eq!(state["result"]["models"][0]["model_id"], model_id);
    drop(input);
    drop(reopened);
    std::fs::remove_dir_all(directory).unwrap();
}
