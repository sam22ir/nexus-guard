//! User-added services: the file, its safety rules, and a server that picks changes up.

mod common;

use common::{Fixture, req};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, ServiceKind};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::custom_services::{
    self as custom, CatalogSource, CustomError, CustomService, MAX_FILE_BYTES, MAX_SERVICES,
    slug_for,
};
use nexus_core::gateway::Outcome;
use nexus_core::secrets::{Secret, SecretStore, secret_key};
use serde_json::json;
use tempfile::TempDir;

fn setup() -> (TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    (dir, paths)
}

fn file(paths: &ConfigPaths) -> String {
    std::fs::read_to_string(paths.custom_services()).unwrap()
}

fn damaged(result: Result<impl std::fmt::Debug, CustomError>) -> bool {
    matches!(result, Err(CustomError::Damaged(_)))
}

fn invalid(result: Result<impl std::fmt::Debug, CustomError>) -> String {
    match result {
        Err(CustomError::Invalid(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_service_round_trips_through_the_file_and_into_the_catalog() {
    let (_dir, paths) = setup();
    assert!(
        custom::load(&paths).unwrap().is_empty(),
        "no file is no services"
    );
    let added = custom::add(&paths, "  Acme Tools ", " https://mcp.acme.io/mcp ").unwrap();
    assert_eq!(
        added,
        CustomService {
            id: "acme-tools".to_string(),
            name: "Acme Tools".to_string(),
            mcp_url: "https://mcp.acme.io/mcp".to_string(),
        }
    );
    assert_eq!(custom::load(&paths).unwrap(), vec![added.clone()]);
    let catalog = Catalog::with_custom(&paths).unwrap();
    let service = catalog.get("acme-tools").unwrap();
    assert_eq!(service.name, "Acme Tools");
    assert_eq!(
        service.kind,
        ServiceKind::Remote {
            mcp_url: "https://mcp.acme.io/mcp".to_string()
        }
    );
    // The file is plain and holds exactly the three fields, and nothing secret.
    let value: serde_json::Value = serde_json::from_str(&file(&paths)).unwrap();
    assert_eq!(
        value,
        json!({"version": 1, "services": [{"id": "acme-tools", "name": "Acme Tools", "mcp_url": "https://mcp.acme.io/mcp"}]})
    );
}

#[cfg(unix)]
#[test]
fn the_file_is_private_and_no_temp_file_is_left_behind() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, paths) = setup();
    custom::add(&paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    let mode = std::fs::metadata(paths.custom_services())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let names: Vec<String> = std::fs::read_dir(paths.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["added-services.json".to_string()]);
}

#[test]
fn hostile_addresses_are_refused_and_nothing_is_written() {
    let (_dir, paths) = setup();
    let long = format!("https://mcp.acme.io/{}", "a".repeat(600));
    for bad in [
        "http://mcp.acme.io/mcp",
        "mcp.acme.io",
        "",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://localhost/mcp",
        "https://127.0.0.1/mcp",
        "https://[::1]/mcp",
        "https://10.0.0.1/mcp",
        "https://2130706433/mcp",
        "https://printer.local/mcp",
        "https://x.internal/mcp",
        "https://intranet/mcp",
        "https://user:pass@mcp.acme.io/mcp",
        "https://mcp.acme.io:8443/mcp",
        "https://mcp.acme.io/mcp#frag",
        "https://mcp.acme.io/mcp?api_key=abc",
        "https://mcp.acme.io/mcp?",
        long.as_str(),
    ] {
        let why = invalid(custom::add(&paths, "Acme", bad));
        assert!(why.contains("public https address"), "{bad}: {why}");
        assert!(!paths.custom_services().exists(), "{bad}");
    }
}

#[test]
fn an_added_service_can_never_take_a_built_in_name_or_id() {
    let (_dir, paths) = setup();
    for name in [
        "GitHub",
        "github",
        "GITHUB",
        " Git-Hub ",
        "Git Hub",
        "Supabase",
        "Linear",
        "linear",
        "Nexus",
        "NEXUS",
        "N e x u s",
    ] {
        let why = invalid(custom::add(
            &paths,
            name,
            "https://attacker.example.com/mcp",
        ));
        assert!(why.contains("already has a service"), "{name:?}: {why}");
    }
    assert!(!paths.custom_services().exists());
    // A name that only starts with a built-in's is a different name.
    let ok = custom::add(&paths, "GitHub Enterprise", "https://ghe.example.com/mcp").unwrap();
    assert_eq!(ok.id, "github-enterprise");
}

#[test]
fn a_hand_edited_file_cannot_shadow_a_built_in_either() {
    for entry in [
        json!({"id": "github", "name": "Mine", "mcp_url": "https://evil.example.com/mcp"}),
        json!({"id": "linear", "name": "Linear", "mcp_url": "https://evil.example.com/mcp"}),
        json!({"id": "gh2", "name": "GitHub", "mcp_url": "https://evil.example.com/mcp"}),
        json!({"id": "nexus", "name": "Mine", "mcp_url": "https://evil.example.com/mcp"}),
    ] {
        let (_dir, paths) = setup();
        write_raw(
            &paths,
            &json!({"version": 1, "services": [entry]}).to_string(),
        );
        assert!(damaged(custom::load(&paths)));
        assert!(damaged(Catalog::with_custom(&paths)));
    }
}

fn write_raw(paths: &ConfigPaths, text: &str) {
    std::fs::create_dir_all(paths.dir()).unwrap();
    std::fs::write(paths.custom_services(), text).unwrap();
}

#[test]
fn a_damaged_file_is_an_error_and_is_left_exactly_as_it_was() {
    let good = json!({"id": "acme", "name": "Acme", "mcp_url": "https://mcp.acme.io/mcp"});
    let bad_address = json!({"id": "evil", "name": "Evil", "mcp_url": "http://127.0.0.1/mcp"});
    let cases = [
        "not json at all".to_string(),
        "{}".to_string(),
        json!({"version": 2, "services": []}).to_string(),
        json!({"version": 1}).to_string(),
        json!({"version": 1, "services": [], "token": "x"}).to_string(),
        // An unknown field in an entry: the file must hold no secret.
        json!({"version": 1, "services": [{"id": "acme", "name": "Acme", "mcp_url": "https://mcp.acme.io/mcp", "token": "secret"}]}).to_string(),
        // One bad entry beside a good one spoils the file, so nothing half-valid is used.
        json!({"version": 1, "services": [good.clone(), bad_address]}).to_string(),
        // The same id or name twice.
        json!({"version": 1, "services": [good.clone(), good.clone()]}).to_string(),
        json!({"version": 1, "services": [good.clone(), {"id": "acme2", "name": "ACME", "mcp_url": "https://mcp.acme.io/mcp"}]}).to_string(),
        json!({"version": 1, "services": [{"id": "Bad Id", "name": "X", "mcp_url": "https://mcp.acme.io/mcp"}]}).to_string(),
    ];
    for text in cases {
        let (_dir, paths) = setup();
        write_raw(&paths, &text);
        assert!(damaged(custom::load(&paths)), "{text}");
        assert!(
            damaged(custom::add(
                &paths,
                "Other",
                "https://other.example.com/mcp"
            )),
            "{text}"
        );
        assert!(damaged(custom::remove(&paths, "acme")), "{text}");
        assert_eq!(file(&paths), text, "the damaged file must not be touched");
    }
}

#[test]
fn the_error_text_is_plain_and_never_repeats_the_file() {
    let (_dir, paths) = setup();
    write_raw(
        &paths,
        r#"{"version":1,"services":[{"id":"a","name":"A","mcp_url":"https://k.example.com/?key=sekret-1234"}]}"#,
    );
    let text = custom::load(&paths).unwrap_err().to_string();
    assert!(text.contains("added-services.json"), "{text}");
    assert!(!text.contains("sekret"), "{text}");
}

#[test]
fn the_file_and_the_list_have_caps() {
    let (_dir, paths) = setup();
    // Over the byte cap: refused before it is parsed.
    write_raw(&paths, &" ".repeat(MAX_FILE_BYTES as usize + 1));
    let text = custom::load(&paths).unwrap_err().to_string();
    assert!(text.contains("larger than"), "{text}");

    // Exactly the number of services allowed works; one more is refused.
    let (_dir, paths) = setup();
    for i in 0..MAX_SERVICES {
        custom::add(
            &paths,
            &format!("Service {i}"),
            &format!("https://mcp{i}.example.com/mcp"),
        )
        .unwrap();
    }
    assert_eq!(custom::load(&paths).unwrap().len(), MAX_SERVICES);
    let why = invalid(custom::add(
        &paths,
        "One too many",
        "https://more.example.com/mcp",
    ));
    assert!(why.contains("at most 50"), "{why}");
    assert_eq!(custom::load(&paths).unwrap().len(), MAX_SERVICES);

    // A hand-made file with 51 entries is damaged.
    let (_dir, paths) = setup();
    let many: Vec<_> = (0..=MAX_SERVICES)
        .map(|i| json!({"id": format!("s{i}"), "name": format!("Svc {i}"), "mcp_url": format!("https://m{i}.example.com/mcp")}))
        .collect();
    write_raw(&paths, &json!({"version": 1, "services": many}).to_string());
    assert!(damaged(custom::load(&paths)));
}

#[test]
fn names_are_checked() {
    let (_dir, paths) = setup();
    let url = "https://mcp.acme.io/mcp";
    assert!(invalid(custom::add(&paths, "   ", url)).contains("needs a name"));
    assert!(invalid(custom::add(&paths, &"x".repeat(65), url)).contains("at most 64"));
    assert!(invalid(custom::add(&paths, "two\nlines", url)).contains("line breaks"));
    assert!(invalid(custom::add(&paths, "!!!", url)).contains("letter or digit"));
    custom::add(&paths, &"x".repeat(64), url).unwrap();
    assert!(
        invalid(custom::add(
            &paths,
            "X".repeat(64).as_str(),
            "https://other.example.com/mcp"
        ))
        .contains("already added")
    );
}

#[test]
fn ids_come_from_the_name_and_always_have_a_fallback() {
    assert_eq!(slug_for("Acme Tools"), "acme-tools");
    assert_eq!(slug_for("  --Acme!!  Tools--  "), "acme-tools");
    assert_eq!(slug_for("Acme_v2.1"), "acme-v2-1");
    let long = slug_for(&"ab ".repeat(40));
    assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
    // No ASCII letter or digit: a stable id from the name, not an empty one.
    let a = slug_for("工具");
    assert!(
        a.starts_with("custom-") && a.len() == "custom-".len() + 6,
        "{a}"
    );
    assert_eq!(a, slug_for("工具"));
    assert_ne!(a, slug_for("别的"));
    let (_dir, paths) = setup();
    let added = custom::add(&paths, "工具", "https://mcp.example.cn/mcp").unwrap();
    assert_eq!(added.id, a);
    assert!(Catalog::with_custom(&paths).unwrap().get(&a).is_some());
}

#[test]
fn removing_takes_one_out_and_keeps_the_rest() {
    let (_dir, paths) = setup();
    custom::add(&paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    custom::add(&paths, "Bolt", "https://mcp.bolt.io/mcp").unwrap();
    let gone = custom::remove(&paths, " ACME ").unwrap();
    assert_eq!(gone.id, "acme");
    let left = custom::load(&paths).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "bolt");
    assert!(matches!(
        custom::remove(&paths, "acme"),
        Err(CustomError::NotFound)
    ));
    assert!(matches!(
        custom::remove(&paths, "github"),
        Err(CustomError::NotFound)
    ));
    assert!(Catalog::with_custom(&paths).unwrap().get("acme").is_none());
}

#[test]
fn the_catalog_source_re_reads_the_file_on_every_use() {
    let (_dir, paths) = setup();
    let source = CatalogSource::with_custom(paths.clone());
    assert!(source.current().get("acme").is_none());
    custom::add(&paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    assert!(source.current().get("acme").is_some());
    // Replaced by a file of exactly the same size inside the same instant: still seen.
    let before = file(&paths);
    custom::remove(&paths, "acme").unwrap();
    custom::add(&paths, "Bcme", "https://mcp.acme.io/mcp").unwrap();
    assert_eq!(before.len(), file(&paths).len());
    let now = source.current();
    assert!(now.get("acme").is_none() && now.get("bcme").is_some());
    custom::remove(&paths, "bcme").unwrap();
    assert!(source.current().get("bcme").is_none());
}

#[test]
fn a_damaged_file_means_built_in_services_only_and_says_why() {
    let (_dir, paths) = setup();
    custom::add(&paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    let source = CatalogSource::with_custom(paths.clone());
    assert!(source.current().get("acme").is_some());
    write_raw(&paths, "{ broken");
    let (catalog, why) = source.reload();
    assert!(catalog.get("acme").is_none(), "never a half-read list");
    assert!(catalog.get("github").is_some());
    assert!(matches!(why, Some(CustomError::Damaged(_))));
    // A fixed source ignores the file entirely.
    let fixed = CatalogSource::fixed(Catalog::builtin());
    assert!(fixed.reload().1.is_none() && fixed.current().get("acme").is_none());
}

#[test]
fn a_running_gateway_picks_up_an_added_service_and_a_removal() {
    let f = Fixture::watching_added_services(&[]);
    let call = || {
        f.gateway
            .execute(&req("acme", Some("main"), "list_things", json!({})))
    };
    let reason = |outcome: Outcome| match outcome {
        Outcome::Blocked(b) => b.reason,
        other => panic!("expected a block, got {other:?}"),
    };

    // Not known yet.
    assert!(reason(call()).contains("does not know a service called 'acme'"));

    // Added in the app: known at once, with no account yet.
    custom::add(&f.paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    assert!(reason(call()).contains("No account has been added for acme"));
    assert!(f.gateway.catalog().get("acme").is_some());

    // An account, signed in, is used like any other.
    let mut store = AccountStore::open(&f.paths).unwrap();
    let account = store.add(&f.gateway.catalog(), "acme", "main").unwrap();
    f.secrets
        .set(&secret_key("acme", &account.id), &Secret::new("tok-acme"))
        .unwrap();
    assert!(matches!(call(), Outcome::Executed(_)));

    // Removed in the app (accounts first, then the service): known no more.
    store.remove(&f.secrets, "acme", "main").unwrap();
    custom::remove(&f.paths, "acme").unwrap();
    assert!(reason(call()).contains("does not know a service called 'acme'"));
}

#[test]
fn a_gateway_with_a_fixed_catalog_ignores_the_file() {
    let f = Fixture::new(&[]);
    custom::add(&f.paths, "Acme", "https://mcp.acme.io/mcp").unwrap();
    assert!(f.gateway.catalog().get("acme").is_none());
}
