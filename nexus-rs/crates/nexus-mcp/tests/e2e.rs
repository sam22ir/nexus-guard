//! End to end: a Nexus server on an ephemeral port, a fake upstream MCP server and a fake
//! secret store, driven over HTTP with JSON-RPC the way an agent would.

mod common;

use common::*;
use nexus_core::policy::Mode;
use serde_json::{Value, json};

fn names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

/// The M2 acceptance session: initialize, tools/list, an allowed read, a blocked write and
/// a blocked unknown account, all over HTTP.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_real_json_rpc_session_allows_a_read_and_blocks_a_write_and_an_unknown_account() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    let mut agent = Rpc::new(nexus.port, &nexus.token);

    let init = agent.initialize("e2e-agent").await;
    assert_eq!(init["result"]["serverInfo"]["name"], "nexus");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("nexus.accounts")
    );
    assert!(agent.session().is_some(), "the server hands out a session id");

    // Only the three dotted tools are listed, with annotations.
    let list = agent.call("tools/list", json!({})).await;
    assert_eq!(
        names(&list),
        ["nexus.accounts", "nexus.request_access", "nexus.execute"]
    );
    let by_name = |n: &str| {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by_name("nexus.accounts")["annotations"]["readOnlyHint"], true);
    assert_eq!(by_name("nexus.execute")["annotations"]["readOnlyHint"], false);
    assert_eq!(by_name("nexus.execute")["annotations"]["destructiveHint"], false);

    // An allowed read: forwarded with the account's token, after a fresh tools/list.
    let (read, is_error) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "linear", "account": "work", "operation": "list_issues", "arguments": {"team": "core"}}),
        )
        .await;
    assert!(!is_error, "{read}");
    assert!(read.as_str().unwrap().contains("ran list_issues"));
    let log = nexus.upstream.log();
    let methods: Vec<&str> = log.iter().map(|l| l.method.as_str()).collect();
    let list_at = methods.iter().position(|m| *m == "tools/list").unwrap();
    let call_at = methods.iter().position(|m| *m == "tools/call").unwrap();
    assert!(list_at < call_at, "the tool list is read before the call: {methods:?}");
    assert!(log.iter().all(|l| l.token.as_deref() == Some(TOKEN_A) || l.method == "DELETE"));
    let calls = nexus.upstream.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].arguments, Some(json!({"team": "core"})));

    // A blocked write: the account is read-only.
    nexus.upstream.clear_log();
    let (write, is_error) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "linear", "account": "work", "operation": "create_issue", "arguments": {"title": "x"}}),
        )
        .await;
    assert!(is_error);
    assert_eq!(write["decision"], "block");
    assert!(write["reason"].as_str().unwrap().contains("safe-writes"), "{write}");
    assert!(nexus.upstream.tool_calls().is_empty(), "a blocked write is never forwarded");

    // A blocked unknown account: no upstream contact at all.
    nexus.upstream.clear_log();
    let (unknown, is_error) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "linear", "account": "nobody", "operation": "list_issues"}),
        )
        .await;
    assert!(is_error);
    assert_eq!(unknown["decision"], "block");
    assert!(unknown["reason"].as_str().unwrap().contains("work"), "lists the valid choices: {unknown}");
    assert!(nexus.upstream.log().is_empty(), "nothing was contacted");

    // The audit log has all three decisions, under the agent's own name, and no token.
    let audit = nexus.audit_text();
    assert!(audit.lines().count() >= 3);
    assert!(audit.contains("e2e-agent"));
    assert!(!audit.contains(TOKEN_A));
    assert!(!audit.contains(&nexus.token));
}
