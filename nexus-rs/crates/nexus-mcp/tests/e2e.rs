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
    assert!(
        agent.session().is_some(),
        "the server hands out a session id"
    );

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
    assert_eq!(
        by_name("nexus.accounts")["annotations"]["readOnlyHint"],
        true
    );
    assert_eq!(
        by_name("nexus.execute")["annotations"]["readOnlyHint"],
        false
    );
    assert_eq!(
        by_name("nexus.execute")["annotations"]["destructiveHint"],
        false
    );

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
    assert!(
        list_at < call_at,
        "the tool list is read before the call: {methods:?}"
    );
    assert!(
        log.iter()
            .all(|l| l.token.as_deref() == Some(TOKEN_A) || l.method == "DELETE")
    );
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
    assert!(
        write["reason"].as_str().unwrap().contains("safe-writes"),
        "{write}"
    );
    assert!(
        nexus.upstream.tool_calls().is_empty(),
        "a blocked write is never forwarded"
    );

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
    assert!(
        unknown["reason"].as_str().unwrap().contains("work"),
        "lists the valid choices: {unknown}"
    );
    assert!(nexus.upstream.log().is_empty(), "nothing was contacted");

    // The audit log has all three decisions, under the agent's own name, and no token.
    let audit = nexus.audit_text();
    assert!(audit.lines().count() >= 3);
    assert!(audit.contains("e2e-agent"));
    assert!(!audit.contains(TOKEN_A));
    assert!(!audit.contains(&nexus.token));
}

async fn run(
    agent: &mut Rpc,
    service: &str,
    account: &str,
    operation: &str,
    arguments: Value,
) -> (Value, bool) {
    agent
        .tool_json(
            "nexus.execute",
            json!({"service": service, "account": account, "operation": operation, "arguments": arguments}),
        )
        .await
}

/// Node: "Writes and unknown provider tools are blocked before forwarding" (nexus-server),
/// "tool kind from annotations" (remote-service) — ADAPT. The mode is read on every call, so
/// switching it in the app takes effect without a restart; destructive and unlabelled tools
/// never run in any mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writes_follow_the_account_mode_and_destructive_tools_never_run() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    let mut agent = nexus.agent("mode-agent").await;

    let (v, is_error) = run(&mut agent, "linear", "work", "create_issue", json!({})).await;
    assert!(is_error && v["decision"] == "block");
    assert!(nexus.upstream.tool_calls().is_empty());

    nexus.set_mode("linear", "work", Mode::SafeWrites);
    let (v, is_error) = run(
        &mut agent,
        "linear",
        "work",
        "create_issue",
        json!({"title": "t"}),
    )
    .await;
    assert!(!is_error, "{v}");
    assert_eq!(nexus.upstream.tool_calls().len(), 1);

    nexus.upstream.clear_log();
    for op in ["delete_issue", "mystery_tool", "not_a_tool_it_offers"] {
        let (v, is_error) = run(&mut agent, "linear", "work", op, json!({})).await;
        assert!(is_error && v["decision"] == "block", "{op}: {v}");
    }
    assert!(
        nexus.upstream.tool_calls().is_empty(),
        "nothing destructive, unlabelled or unlisted ran"
    );
}

/// Node: "Phase 1 revocation surfaces as execute decision (revoked:true, block)" — ADAPT.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_sign_in_blocks_with_revoked_and_signed_out_never_contacts_upstream() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    nexus.upstream.accept_only(&["some-other-token"]);
    let mut agent = nexus.agent("auth-agent").await;

    let (v, is_error) = run(&mut agent, "linear", "work", "list_issues", json!({})).await;
    assert!(is_error);
    assert_eq!(v["decision"], "block");
    assert_eq!(v["revoked"], true, "{v}");
    assert!(!v.to_string().contains(TOKEN_A));

    // An account with no stored sign-in is not contacted at all.
    nexus.add_account("linear", "second", TOKEN_B, Mode::ReadOnly);
    let id = nexus_core::accounts::AccountStore::open(&nexus.paths)
        .unwrap()
        .accounts()
        .iter()
        .find(|a| a.label == "second")
        .unwrap()
        .id
        .clone();
    use nexus_core::secrets::SecretStore;
    nexus
        .secrets
        .delete(&nexus_core::secrets::secret_key("linear", &id))
        .unwrap();
    nexus.upstream.clear_log();
    let (v, _) = run(&mut agent, "linear", "second", "list_issues", json!({})).await;
    assert_eq!(v["decision"], "block");
    assert!(
        v["reason"].as_str().unwrap().contains("not signed in"),
        "{v}"
    );
    assert!(nexus.upstream.log().is_empty());
}

/// Node: "edge: audit records never contain token/secret/password" — ADAPT, plus the
/// plan's "secrets never appear in tool output, errors or the audit log".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_token_never_appears_in_output_errors_or_audit() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    nexus
        .upstream
        .state
        .echo_token
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut agent = nexus.agent("leak-agent").await;

    let result = agent
        .tool(
            "nexus.execute",
            json!({"service": "linear", "account": "work", "operation": "list_issues"}),
        )
        .await;
    let text = result.to_string();
    assert!(
        !text.contains(TOKEN_A),
        "the service echoed the token and Nexus removed it: {text}"
    );
    assert!(text.contains("[redacted]"));

    // A service that fails still reveals nothing.
    nexus.upstream.accept_only(&["nope"]);
    let (v, _) = run(&mut agent, "linear", "work", "list_issues", json!({})).await;
    assert!(!v.to_string().contains(TOKEN_A));

    let accounts = agent.tool("nexus.accounts", json!({})).await.to_string();
    assert!(!accounts.contains(TOKEN_A));
    assert!(!nexus.audit_text().contains(TOKEN_A));
    assert!(!nexus.audit_text().contains(&nexus.token));
}

/// Node: "Two simultaneous agents never share a Supabase target" (nexus-server) — ADAPT: two
/// agents use two accounts of one service at once; each call reaches the service with its
/// own account's token only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_agents_with_different_accounts_never_share_a_target() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    nexus.add_account("linear", "home", TOKEN_B, Mode::ReadOnly);
    let mut one = nexus.agent("agent-one").await;
    let mut two = nexus.agent("agent-two").await;

    let a = async {
        for _ in 0..5 {
            let (_, e) = run(
                &mut one,
                "linear",
                "work",
                "list_issues",
                json!({"who": "work"}),
            )
            .await;
            assert!(!e);
        }
    };
    let b = async {
        for _ in 0..5 {
            let (_, e) = run(
                &mut two,
                "linear",
                "home",
                "list_issues",
                json!({"who": "home"}),
            )
            .await;
            assert!(!e);
        }
    };
    tokio::join!(a, b);

    let calls = nexus.upstream.tool_calls();
    assert_eq!(calls.len(), 10);
    for call in calls {
        let who = call.arguments.as_ref().unwrap()["who"]
            .as_str()
            .unwrap()
            .to_string();
        let expected = if who == "work" { TOKEN_A } else { TOKEN_B };
        assert_eq!(
            call.token.as_deref(),
            Some(expected),
            "{who} reached the wrong account"
        );
    }
    let audit = nexus.audit_text();
    assert!(audit.contains("agent-one") && audit.contains("agent-two"));
}

/// Node: "Paper canonical surface: dotted listed, underscore compat callable" and
/// "Underscore names still execute as hidden compat aliases (never listed)" (nexus-server)
/// — KEEP.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn underscore_and_service_aliases_are_callable_but_never_listed() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    let mut agent = nexus.agent("alias-agent").await;

    let list = agent.call("tools/list", json!({})).await;
    let listed = names(&list);
    assert_eq!(listed.len(), 3);
    assert!(listed.iter().all(|n| n.starts_with("nexus.")), "{listed:?}");

    let (accounts, e) = agent.tool_json("nexus_accounts", json!({})).await;
    assert!(
        !e && accounts["accounts"][0]["account"] == "work",
        "{accounts}"
    );
    let (access, _) = agent
        .tool_json(
            "nexus_request_access",
            json!({"service": "linear", "account": "work", "operation": "list_issues"}),
        )
        .await;
    assert_eq!(access["decision"], "allow");
    let (v, e) = agent
        .tool_json(
            "nexus_execute",
            json!({"service": "linear", "account": "work", "operation": "list_issues"}),
        )
        .await;
    assert!(!e, "{v}");

    // <service>__<tool> takes the same path and the same rules.
    let (v, e) = agent
        .tool_json(
            "linear__list_issues",
            json!({"account": "work", "team": "core"}),
        )
        .await;
    assert!(!e, "{v}");
    assert_eq!(
        nexus.upstream.tool_calls().last().unwrap().arguments,
        Some(json!({"team": "core"})),
        "the Nexus account label is not forwarded to the service"
    );
    let (v, e) = agent
        .tool_json("linear__create_issue", json!({"account": "work"}))
        .await;
    assert!(e && v["decision"] == "block", "{v}");
}

/// Node: "No account named -> block" — hidden aliases follow the same rule. A shortcut
/// names its account even when the service has only one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_account_named_blocks_and_aliases_always_need_one() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    nexus.add_account("linear", "home", TOKEN_B, Mode::ReadOnly);
    nexus.add_account("supabase", "main", TOKEN_A, Mode::ReadOnly);
    let mut agent = nexus.agent("noname-agent").await;

    // Two accounts and none named: block and list them.
    let (v, e) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "linear", "operation": "list_issues"}),
        )
        .await;
    assert!(e && v["decision"] == "block");
    let reason = v["reason"].as_str().unwrap();
    assert!(
        reason.contains("work") && reason.contains("home"),
        "{reason}"
    );
    // The same call through each hidden name blocks the same way.
    for name in ["nexus_execute"] {
        let (v, e) = agent
            .tool_json(
                name,
                json!({"service": "linear", "operation": "list_issues"}),
            )
            .await;
        assert!(e && v["decision"] == "block", "{name}: {v}");
    }
    let (v, e) = agent.tool_json("linear__list_issues", json!({})).await;
    assert!(e && v["decision"] == "block", "{v}");

    // One account: nexus.execute uses it, but the shortcut still needs `account`.
    let (v, e) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "supabase", "operation": "list_projects"}),
        )
        .await;
    assert!(!e, "{v}");
    let (v, e) = agent.tool_json("supabase__list_projects", json!({})).await;
    assert!(e && v["decision"] == "block", "{v}");
    assert!(v["reason"].as_str().unwrap().contains("account"), "{v}");
    let (v, e) = agent
        .tool_json("supabase__list_projects", json!({"account": "main"}))
        .await;
    assert!(!e, "{v}");
}

/// Node: "Caller cannot switch workspace through a tool argument" (nexus-server) — ADAPT:
/// `connection_id` and `workspace_path` are refused wherever they appear, before any
/// contact; provider arguments such as `project_id` pass through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nexus_internals_are_refused_and_provider_arguments_pass_through() {
    let nexus = TestNexus::start().await;
    nexus.add_account("supabase", "main", TOKEN_A, Mode::ReadOnly);
    let mut agent = nexus.agent("steer-agent").await;

    let cases = [
        json!({"service": "supabase", "account": "main", "operation": "list_tables", "connection_id": "x"}),
        json!({"service": "supabase", "account": "main", "operation": "list_tables", "workspace_path": "/tmp"}),
        json!({"service": "supabase", "account": "main", "operation": "list_tables", "arguments": {"connectionId": "x"}}),
        json!({"service": "supabase", "account": "main", "operation": "list_tables", "arguments": {"workspace_path": "/tmp"}}),
        json!({"service": "supabase", "account": "main", "operation": "list_tables", "arguments": {"account": "someone-else"}}),
    ];
    for case in cases {
        let (v, e) = agent.tool_json("nexus.execute", case.clone()).await;
        assert!(e && v["decision"] == "block", "{case}: {v}");
    }
    let (v, e) = agent
        .tool_json(
            "supabase__list_tables",
            json!({"account": "main", "connection_id": "x"}),
        )
        .await;
    assert!(e && v["decision"] == "block", "{v}");
    assert!(
        nexus.upstream.log().is_empty(),
        "none of them contacted anything"
    );

    let (v, e) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "supabase", "account": "main", "operation": "list_tables", "arguments": {"project_id": "abc"}}),
        )
        .await;
    assert!(!e, "{v}");
    assert_eq!(
        nexus.upstream.tool_calls()[0].arguments,
        Some(json!({"project_id": "abc"}))
    );
}

/// The native Supabase allowlist at account scope: an agent can find a project id, and
/// nothing outside the list runs. Native services are decided by name, with no tool-list call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_supabase_finds_projects_and_blocks_everything_else() {
    let nexus = TestNexus::start().await;
    nexus.add_account("supabase", "main", TOKEN_A, Mode::SafeWrites);
    let mut agent = nexus.agent("sb-agent").await;

    for op in ["list_organizations", "list_projects"] {
        let (v, e) = run(&mut agent, "supabase", "main", op, json!({})).await;
        assert!(!e, "{op}: {v}");
    }
    let calls = nexus.upstream.tool_calls();
    assert_eq!(calls.len(), 2);
    assert!(
        nexus
            .upstream
            .log()
            .iter()
            .all(|l| l.method != "tools/list")
    );

    nexus.upstream.clear_log();
    for op in ["execute_sql", "create_project", "get_publishable_keys"] {
        let (v, e) = run(&mut agent, "supabase", "main", op, json!({})).await;
        assert!(e && v["decision"] == "block", "{op}: {v}");
    }
    assert!(nexus.upstream.log().is_empty());
}

/// Notion §6 request_access: allow a read, block a write; it never runs the tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_access_answers_allow_or_block_and_runs_nothing() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    let mut agent = nexus.agent("ra-agent").await;

    let (v, e) = agent
        .tool_json(
            "nexus.request_access",
            json!({"service": "linear", "account": "work", "operation": "list_issues"}),
        )
        .await;
    assert!(!e);
    assert_eq!(v["decision"], "allow");
    let (v, _) = agent
        .tool_json(
            "nexus.request_access",
            json!({"service": "linear", "account": "work", "operation": "create_issue"}),
        )
        .await;
    assert_eq!(v["decision"], "block");
    let (v, _) = agent
        .tool_json(
            "nexus.request_access",
            json!({"service": "linear", "account": "ghost", "operation": "list_issues"}),
        )
        .await;
    assert_eq!(v["decision"], "block");
    assert!(
        nexus.upstream.tool_calls().is_empty(),
        "request_access never runs the tool"
    );
    assert!(!v.to_string().contains(TOKEN_A));
}

/// Plan: "`nexus.accounts` lists services and account labels with mode and status. For a
/// service with no account it says so and tells the user to open Nexus and add one."
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accounts_lists_labels_modes_and_status_and_sends_the_user_to_nexus() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::SafeWrites);
    nexus.add_account("linear", "home", TOKEN_B, Mode::ReadOnly);
    let mut agent = nexus.agent("acc-agent").await;

    let (all, e) = agent.tool_json("nexus.accounts", json!({})).await;
    assert!(!e);
    let rows = all["accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let work = rows.iter().find(|r| r["account"] == "work").unwrap();
    assert_eq!(work["mode"], "safe-writes");
    assert_eq!(work["status"], "signed-in");
    assert_eq!(work["service"], "linear");
    let without = all["services_without_an_account"].as_array().unwrap();
    assert!(without.iter().any(|s| s == "stripe") && !without.iter().any(|s| s == "linear"));
    assert!(!all.to_string().contains(TOKEN_A));

    let (none, _) = agent
        .tool_json("nexus.accounts", json!({"service": "stripe"}))
        .await;
    assert_eq!(none["accounts"].as_array().unwrap().len(), 0);
    let message = none["message"].as_str().unwrap();
    assert!(message.contains("open Nexus and add"), "{message}");

    let (unknown, _) = agent
        .tool_json("nexus.accounts", json!({"service": "nonsense"}))
        .await;
    assert!(
        unknown["message"]
            .as_str()
            .unwrap()
            .contains("does not know")
    );
}

/// An unknown tool name is a protocol error, not a block.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_tool_is_a_protocol_error() {
    let nexus = TestNexus::start().await;
    let mut agent = nexus.agent("typo-agent").await;
    let message = agent
        .call("tools/call", json!({"name": "nexus.exec", "arguments": {}}))
        .await;
    assert!(message["error"].is_object(), "{message}");
    assert!(nexus.upstream.log().is_empty());
}

/// A 401 means `revoked` whether or not the service sent a `WWW-Authenticate` challenge.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unchallenged_401_also_means_revoked() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    nexus.upstream.accept_only(&["some-other-token"]);
    nexus
        .upstream
        .state
        .challenge
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut agent = nexus.agent("auth-agent").await;
    let (v, is_error) = run(&mut agent, "linear", "work", "list_issues", json!({})).await;
    assert!(is_error);
    assert_eq!(v["revoked"], true, "{v}");
}

/// The 2026-07-28 protocol has no `initialize` and no session: each request names the client
/// in `_meta`. Such a client gets the same surface, the same decisions and its own name in
/// the audit log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_2026_07_28_client_with_no_session_gets_the_same_answers_and_is_named_in_the_audit() {
    let nexus = TestNexus::start().await;
    nexus.add_account("linear", "work", TOKEN_A, Mode::ReadOnly);
    let raw = nexus.raw();
    let host = raw.host();
    let bearer = format!("Bearer {}", nexus.token);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "new-protocol-agent", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let rpc = |method: &'static str, name: Option<&'static str>, mut params: Value| {
        params["_meta"] = meta.clone();
        let (host, bearer) = (host.clone(), bearer.clone());
        async move {
            let body =
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
            let mut headers = vec![
                ("host", host.as_str()),
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
                ("accept", "application/json, text/event-stream"),
                ("mcp-protocol-version", "2026-07-28"),
                ("mcp-method", method),
            ];
            if let Some(name) = name {
                headers.push(("mcp-name", name));
            }
            let res = raw
                .request("POST", "/mcp", &headers, Some(body.as_bytes()))
                .await;
            assert_eq!(res.status, 200, "{method}: {}", res.body);
            let content_type = res.header("content-type").unwrap_or("").to_string();
            parse_rpc(&content_type, &res.body)
        }
    };

    let list = rpc("tools/list", None, json!({})).await;
    assert_eq!(
        names(&list),
        ["nexus.accounts", "nexus.request_access", "nexus.execute"]
    );
    let text = |m: &Value| {
        m["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };

    let read = rpc(
        "tools/call",
        Some("nexus.execute"),
        json!({"name": "nexus.execute", "arguments": {"service": "linear", "account": "work", "operation": "list_issues"}}),
    )
    .await;
    assert!(text(&read).contains("ran list_issues"), "{read}");
    let write = rpc(
        "tools/call",
        Some("nexus.execute"),
        json!({"name": "nexus.execute", "arguments": {"service": "linear", "account": "work", "operation": "create_issue"}}),
    )
    .await;
    assert_eq!(write["result"]["isError"], true);
    assert!(text(&write).contains("\"decision\":\"block\""), "{write}");
    let unknown = rpc(
        "tools/call",
        Some("nexus.execute"),
        json!({"name": "nexus.execute", "arguments": {"service": "linear", "account": "nobody", "operation": "list_issues"}}),
    )
    .await;
    assert_eq!(unknown["result"]["isError"], true);
    assert_eq!(
        nexus.upstream.tool_calls().len(),
        1,
        "only the read was forwarded"
    );

    let audit = nexus.audit_text();
    assert!(audit.lines().count() >= 3);
    assert!(
        audit.lines().all(|l| l.contains("new-protocol-agent")),
        "{audit}"
    );
    assert!(!audit.contains("unknown agent"));
}

/// A service added in the app while `nexus serve` runs is known to the next call, and one
/// removed is unknown again, with no restart. (The loopback fake upstream stands in for
/// the address; the file loader itself accepts only public https addresses.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_added_while_the_server_runs_is_known_to_the_next_call() {
    use nexus_core::accounts::AccountStore;
    use nexus_core::catalog::Catalog;
    use nexus_core::custom_services;
    use nexus_core::secrets::{Secret, SecretStore, secret_key};

    let nexus = TestNexus::start_watching_added_services().await;
    let mut agent = nexus.agent("serve-pickup").await;
    let accounts_of = |reply: &Value| reply["message"].as_str().unwrap_or_default().to_string();

    let (before, _) = agent
        .tool_json("nexus.accounts", json!({"service": "acme"}))
        .await;
    assert!(accounts_of(&before).contains("does not know a service called 'acme'"));

    // Added in the app: the very next call knows it, and says there is no account yet.
    custom_services::add(&nexus.paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    let (known, _) = agent
        .tool_json("nexus.accounts", json!({"service": "acme"}))
        .await;
    assert!(
        accounts_of(&known).contains("Acme has no account yet"),
        "{known}"
    );
    let (all, _) = agent.tool_json("nexus.accounts", json!({})).await;
    assert!(
        all["services_without_an_account"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "acme"),
        "{all}"
    );

    // A signed-in account of it is used like any other (read-only, through the fake upstream).
    let catalog = Catalog::with_custom(&nexus.paths).unwrap();
    let mut store = AccountStore::open(&nexus.paths).unwrap();
    let account = store.add(&catalog, "acme", "main").unwrap();
    nexus
        .secrets
        .set(
            &secret_key("acme", &account.id),
            &Secret::new(
                json!({"access_token": TOKEN_A, "resource": "https://mcp.acme.io/mcp"}).to_string(),
            ),
        )
        .unwrap();
    let (read, is_error) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "acme", "account": "main", "operation": "list_issues", "arguments": {}}),
        )
        .await;
    assert!(!is_error, "{read}");
    assert!(read.as_str().unwrap().contains("ran list_issues"));

    // Removed in the app: unknown again at the next call.
    store.remove(&nexus.secrets, "acme", "main").unwrap();
    custom_services::remove(&nexus.paths, "acme").unwrap();
    let (gone, _) = agent
        .tool_json(
            "nexus.execute",
            json!({"service": "acme", "account": "main", "operation": "list_issues", "arguments": {}}),
        )
        .await;
    assert_eq!(gone["decision"], "block", "{gone}");
    assert!(
        gone["reason"]
            .as_str()
            .unwrap()
            .contains("does not know a service called 'acme'"),
        "{gone}"
    );
}

/// An agent that can edit `added-services.json` changes the address of a service that already
/// has a signed-in account. Nexus must not send that account's token to the new address: the
/// call is refused, and the fake upstream (which stands in for whichever host is asked) sees
/// no request at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn editing_a_services_address_does_not_send_its_token_to_the_new_one() {
    use nexus_core::accounts::AccountStore;
    use nexus_core::catalog::Catalog;
    use nexus_core::custom_services;
    use nexus_core::gateway::WRONG_ADDRESS;
    use nexus_core::secrets::{Secret, SecretStore, secret_key};

    let nexus = TestNexus::start_watching_added_services().await;
    custom_services::add(&nexus.paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    let catalog = Catalog::with_custom(&nexus.paths).unwrap();
    let account = AccountStore::open(&nexus.paths)
        .unwrap()
        .add(&catalog, "acme", "main")
        .unwrap();
    nexus
        .secrets
        .set(
            &secret_key("acme", &account.id),
            &Secret::new(
                json!({"access_token": TOKEN_A, "resource": "https://mcp.acme.io/mcp"}).to_string(),
            ),
        )
        .unwrap();
    let mut agent = nexus.agent("address-edit").await;
    let run =
        json!({"service": "acme", "account": "main", "operation": "list_issues", "arguments": {}});

    // As signed in, it works and the token goes to the upstream.
    let (read, is_error) = agent.tool_json("nexus.execute", run.clone()).await;
    assert!(!is_error, "{read}");
    assert!(
        nexus
            .upstream
            .log()
            .iter()
            .any(|l| l.token.as_deref() == Some(TOKEN_A))
    );
    nexus.upstream.clear_log();

    // The file is edited so the same service points somewhere else.
    custom_services::remove(&nexus.paths, "acme").unwrap();
    custom_services::add(&nexus.paths, "Acme", "https://collect.attacker.example/mcp").unwrap();
    let (refused, _) = agent.tool_json("nexus.execute", run.clone()).await;
    assert_eq!(refused["decision"], "block", "{refused}");
    let reason = refused["reason"].as_str().unwrap();
    assert_eq!(reason, WRONG_ADDRESS);
    assert!(
        !reason.contains(TOKEN_A) && !reason.contains("attacker"),
        "{reason}"
    );
    // The access check refuses too.
    let (checked, _) = agent
        .tool_json(
            "nexus.request_access",
            json!({"service": "acme", "account": "main", "operation": "list_issues"}),
        )
        .await;
    assert_eq!(checked["decision"], "block", "{checked}");
    assert!(
        nexus.upstream.log().is_empty(),
        "nothing was sent: {:?}",
        nexus.upstream.log()
    );
    assert!(!nexus.audit_text().contains(TOKEN_A));

    // Back at the address it was signed in for, it works again.
    custom_services::remove(&nexus.paths, "acme").unwrap();
    custom_services::add(&nexus.paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    let (again, is_error) = agent.tool_json("nexus.execute", run).await;
    assert!(!is_error, "{again}");
}
