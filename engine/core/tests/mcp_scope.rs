//! MCP servers load on demand: a single-purpose server (here one named `ida`, recognized as the
//! IDA Pro server) keeps its tools out of requests until the thread's task is about its job.
//!
//! Needs the `odex-mcp-test-server` binary (`cargo build -p odex-mcp-client --bins`; a workspace
//! test run builds it). Each test is skipped when the binary is missing.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;
use odex_mock_vllm::MockReply;
use odex_protocol::*;
use serde_json::json;

fn mcp_test_server() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.parent()?;
    let p = dir.join(format!("odex-mcp-test-server{}", std::env::consts::EXE_SUFFIX));
    p.exists().then_some(p)
}

/// An engine with two MCP servers running the same test binary: `ida` (scoped by its name) and
/// `calc` (no scope, always on).
async fn start(extra: &str) -> Option<Harness> {
    let Some(server) = mcp_test_server() else {
        eprintln!("mcp_scope: skipped (build the test server with `cargo build -p odex-mcp-client --bins`)");
        return None;
    };
    let cfg = format!(
        "[mcp]\nlazy_tools = \"never\"\n[mcp_servers.ida]\ncommand = '{0}'\nenabled_tools = [\"echo\", \"add\"]\n{extra}\n[mcp_servers.calc]\ncommand = '{0}'\nenabled_tools = [\"add\"]\n",
        server.display()
    );
    let h = harness(32768, &cfg).await;
    odex_core::extensions::sync_mcp(&h.engine).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let list = odex_core::api::mcp_list(&h.engine);
        if list.servers.iter().filter(|s| s.state == McpServerState::Ready).count() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "MCP servers did not start: {:?}", list.servers);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Some(h)
}

fn system_text(h: &Harness) -> String {
    let req = h.server.last_request().unwrap();
    req.messages()
        .iter()
        .filter(|m| m["role"] == "system")
        .map(odex_mock_vllm::RecordedRequest::message_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn ida_tools(names: &[String]) -> Vec<&String> {
    names.iter().filter(|n| n.starts_with("mcp__ida__")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scoped_server_stays_out_of_unrelated_tasks() {
    let Some(h) = start("").await else { return };
    let status = odex_core::api::mcp_list(&h.engine);
    let ida = status.servers.iter().find(|s| s.name == "ida").unwrap();
    assert!(ida.on_demand && ida.scope_source == "builtin", "{ida:?}");
    assert!(ida.purpose.as_deref().unwrap().contains("IDA Pro"));
    let calc = status.servers.iter().find(|s| s.name == "calc").unwrap();
    assert!(!calc.on_demand && calc.purpose.is_none());

    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("Done."));
    h.run(&tid, "Add a sidebar to the React app and validate the form input.").await;
    let names = h.server.last_request().unwrap().tool_names();
    assert!(ida_tools(&names).is_empty(), "IDA tools must not be offered for a web task: {names:?}");
    assert!(names.iter().any(|n| n == "mcp__calc__add"), "an unscoped server stays available: {names:?}");
    assert!(names.iter().any(|n| n == "search_tools"), "the model can still ask for the server: {names:?}");
    let sys = system_text(&h);
    assert!(sys.contains("# MCP servers"), "{sys}");
    assert!(sys.contains("- ida: Reverse engineering binaries in IDA Pro"), "{sys}");
    assert!(sys.contains("Not loaded"), "{sys}");
    // the server's own instructions stay out while it is not loaded... the test server gives the
    // same text to both, so there is exactly one copy: calc's
    assert_eq!(sys.matches("Use echo for testing.").count(), 1, "{sys}");
    assert!(!sys.contains("## ida"), "{sys}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_matching_message_loads_the_server_for_the_thread() {
    let Some(h) = start("").await else { return };
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("Looking."));
    h.run(&tid, "Decompile the license check in crackme.exe and tell me what it compares.").await;
    let names = h.server.last_request().unwrap().tool_names();
    assert_eq!(ida_tools(&names).len(), 2, "{names:?}");
    let sys = system_text(&h);
    assert!(
        sys.contains("- ida: Reverse engineering binaries in IDA Pro")
            && sys.contains("Loaded; use it for that work only")
    );
    assert!(sys.contains("## ida"), "its instructions are in the prompt once it is loaded: {sys}");
    let req = h.server.last_request().unwrap();
    let tool = req.body["tools"].as_array().unwrap().iter().find(|t| t["function"]["name"] == "mcp__ida__add").unwrap();
    assert!(
        tool["function"]["description"].as_str().unwrap().starts_with("[MCP ida | only for: Reverse engineering"),
        "{tool}"
    );
    let noticed = h.sink.items().iter().any(|i| {
        matches!(i, ThreadItem::Notice { code: Some(c), message, .. } if c == "mcpLoaded" && message.contains("ida"))
    });
    assert!(noticed, "the thread says why the tools appeared");

    // it stays loaded for later messages in the thread that do not repeat the keyword
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "Now rename that function.").await;
    assert_eq!(ida_tools(&h.server.last_request().unwrap().tool_names()).len(), 2);

    // and another thread is unaffected
    let other = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("ok"));
    h.run(&other, "Fix the failing unit test.").await;
    assert!(ida_tools(&h.server.last_request().unwrap().tool_names()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_model_can_load_a_server_through_search_tools() {
    let Some(h) = start("").await else { return };
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push_all([
        MockReply::tool("search_tools", json!({"query": "ida"})),
        MockReply::tool("mcp__ida__add", json!({"a": 2, "b": 3})),
        MockReply::text("5"),
    ]);
    // no keyword in the message: the model decides the task is about the server's job
    h.run(&tid, "What does sub_401000 do in the sample I have open?").await;
    let reqs = h.server.requests();
    assert!(ida_tools(&reqs[0].tool_names()).is_empty(), "not loaded before the search");
    assert_eq!(ida_tools(&reqs[1].tool_names()).len(), 2, "loaded after the search");
    let result = odex_mock_vllm::RecordedRequest::message_text(reqs[1].messages().last().unwrap());
    assert!(result.contains("Loaded the ida server (2 tools)") && result.contains("mcp__ida__add"), "{result}");
    let called = h.sink.items().iter().any(|i| {
        matches!(i, ThreadItem::McpToolCall { server, tool, status: ItemStatus::Completed, .. } if server == "ida" && tool == "add")
    });
    assert!(called);

    // a search that is about nothing the server does loads nothing
    let other = h.thread(PermissionMode::Auto).await;
    h.server
        .push_all([MockReply::tool("search_tools", json!({"query": "github pull request"})), MockReply::text("none")]);
    h.run(&other, "Open a pull request for this branch.").await;
    let reqs = h.server.requests();
    let last = reqs.last().unwrap();
    assert!(ida_tools(&last.tool_names()).is_empty());
    let result = odex_mock_vllm::RecordedRequest::message_text(last.messages().last().unwrap());
    assert!(result.contains("No MCP tools match") && result.contains("not loaded: ida"), "{result}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn project_files_and_config_decide_too() {
    // `activation = "always"` turns on-demand loading off for a recognized server
    let Some(h) = start("activation = \"always\"").await else { return };
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "Fix the failing unit test.").await;
    assert_eq!(ida_tools(&h.server.last_request().unwrap().tool_names()).len(), 2);
    drop(h);

    // a custom scope: keywords and project files from the config
    let Some(h) = start("purpose = \"Firmware images\"\nkeywords = [\"firmware\"]\nproject_files = [\"*.fw\"]").await
    else {
        return;
    };
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "Decompile this binary.").await;
    assert!(
        ida_tools(&h.server.last_request().unwrap().tool_names()).is_empty(),
        "configured keywords replace the built-in ones"
    );
    std::fs::write(h.work.path().join("router.fw"), b"\x00").unwrap();
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "What is in this folder?").await;
    assert_eq!(ida_tools(&h.server.last_request().unwrap().tool_names()).len(), 2, "the folder has a *.fw file");
    let sys = system_text(&h);
    assert!(sys.contains("- ida: Firmware images. Loaded"), "{sys}");
}
