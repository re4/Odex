//! The plugin directory: plugins that ship with Odex install trusted and bring skills, slash
//! commands and scoped MCP servers; plugins from a marketplace wait for review.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;
use odex_core::plugins;
use odex_mock_vllm::{MockReply, RecordedRequest};
use odex_protocol::*;

fn user_text(req: &RecordedRequest) -> String {
    req.messages()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(RecordedRequest::message_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn mcp_test_server() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.parent()?.join(format!("odex-mcp-test-server{}", std::env::consts::EXE_SUFFIX));
    p.exists().then_some(p)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_builtin_plugin_installs_trusted_with_skills_and_commands() {
    let h = harness(32768, "").await;
    let cat = odex_core::api::plugins_catalog(&h.engine);
    assert_eq!(cat.marketplaces.len(), 1);
    assert!(cat.marketplaces[0].builtin && cat.marketplaces[0].plugins as usize == cat.plugins.len());
    let ids: Vec<&str> = cat.plugins.iter().map(|p| p.id.as_str()).collect();
    for id in [
        "roblox-studio",
        "reverse-engineering",
        "git-workflow",
        "code-review",
        "test-writer",
        "docs-writer",
        "web-frontend",
    ] {
        assert!(ids.contains(&id), "{id} ships with Odex: {ids:?}");
    }
    assert!(cat.plugins.iter().all(|p| !p.installed && !p.update_available && p.marketplace == "builtin"));
    let git = cat.plugins.iter().find(|p| p.id == "git-workflow").unwrap();
    assert_eq!(git.manifest.display_name.as_deref(), Some("Git Workflow"));
    assert!(git.skill_names.contains(&"commit-messages".to_string()));
    assert!(git.manifest.commands.iter().any(|c| c.name == "commit"));
    assert!(!git.manifest.prompts.is_empty());
    assert!(odex_core::api::plugins_commands(&h.engine).commands.is_empty(), "nothing is active before an install");

    let p = plugins::install_from_catalog(&h.engine, "builtin", "git-workflow").await.unwrap();
    assert!(p.trusted && p.enabled && p.builtin, "{p:?}");
    assert_eq!(p.source, "builtin:git-workflow");
    assert!(plugins::install_from_catalog(&h.engine, "builtin", "no-such-plugin").await.is_err());

    let skills = odex_core::api::skills_list(&h.engine, SkillsListParams::default()).skills;
    let skill = skills.iter().find(|s| s.name == "commit-messages").expect("the plugin's skill is listed");
    assert_eq!((skill.scope, skill.plugin.as_deref()), (SkillScope::Plugin, Some("git-workflow")));
    let commands = odex_core::api::plugins_commands(&h.engine).commands;
    let commit = commands.iter().find(|c| c.name == "commit").unwrap();
    assert_eq!(commit.plugin, "git-workflow");
    assert!(!commit.description.is_empty());
    assert!(plugins::actions(&h.engine).iter().any(|a| a.id == "git-fetch-prune"));

    // `/commit ...` keeps the user's line and adds the command's prompt for the model
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("Nothing is staged."));
    h.run(&tid, "/commit mention the ticket ABC-12").await;
    let sent = user_text(&h.server.last_request().unwrap());
    assert!(sent.contains("/commit mention the ticket ABC-12"), "{sent}");
    assert!(sent.contains("<command name=\"commit\" plugin=\"git-workflow\">"), "{sent}");
    assert!(sent.contains("Extra instructions from the user (may be empty): mention the ticket ABC-12"), "{sent}");
    assert!(!sent.contains("$ARGUMENTS"));
    // a slash that is no plugin command is left alone
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "/usr/bin/env is where?").await;
    assert!(!user_text(&h.server.last_request().unwrap()).contains("<command name=\"usr"));

    // installed, up to date; a changed file needs a new look, and the directory offers the original again
    let entry = |h: &Harness| {
        odex_core::api::plugins_catalog(&h.engine).plugins.into_iter().find(|p| p.id == "git-workflow").unwrap()
    };
    assert!(entry(&h).installed && !entry(&h).update_available);
    let file = h.engine.home.plugins_dir().join("git-workflow").join("commands").join("commit.md");
    std::fs::write(&file, "---\ndescription: changed\n---\nDo something else.\n").unwrap();
    let changed = plugins::list(&h.engine).into_iter().find(|p| p.id == "git-workflow").unwrap();
    assert!(!changed.trusted, "edited files are not what was trusted");
    assert!(odex_core::api::plugins_commands(&h.engine).commands.is_empty(), "an untrusted plugin adds nothing");
    assert!(entry(&h).update_available);
    let again = plugins::install_from_catalog(&h.engine, "builtin", "git-workflow").await.unwrap();
    assert!(again.trusted && again.hash == p.hash);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plugin_servers_are_scoped_and_not_started_twice() {
    // the user already runs the IDA server themselves, under their own name
    let h =
        harness(32768, "[mcp_servers.my-ida]\ncommand = \"uvx\"\nargs = [\"ida-nexus\", \"mcp\", \"--agent=odex\"]\n")
            .await;
    plugins::install_from_catalog(&h.engine, "builtin", "reverse-engineering").await.unwrap();
    plugins::install_from_catalog(&h.engine, "builtin", "roblox-studio").await.unwrap();
    let servers = odex_core::extensions::mcp_config(&h.engine);
    assert!(servers.contains_key("my-ida"));
    assert!(
        !servers.contains_key("reverse-engineering-ida"),
        "the same command line is not started twice: {:?}",
        servers.keys()
    );
    // Roblox Studio's server exists on Windows and macOS; it is named like its plugin and carries its scope
    let has_studio = cfg!(any(windows, target_os = "macos"));
    assert_eq!(servers.contains_key("roblox-studio"), has_studio, "{:?}", servers.keys());
    if let Some(s) = servers.get("roblox-studio") {
        assert!(s.purpose.as_deref().unwrap().contains("Roblox"));
        assert_eq!(s.activation.as_deref(), Some("on_demand"));
        assert!(s.keywords.contains(&"luau".to_string()) && !s.project_files.is_empty());
        assert!(s.cwd.as_deref().unwrap().ends_with("roblox-studio"));
    }
    assert_eq!(plugins::server_names(&h.engine, "reverse-engineering"), vec!["reverse-engineering-ida"]);

    // once the user's own copy is switched off, the plugin's takes over
    let h = harness(
        32768,
        "[mcp_servers.my-ida]\ncommand = \"uvx\"\nargs = [\"ida-nexus\", \"mcp\", \"--agent=odex\"]\nenabled = false\n",
    )
    .await;
    plugins::install_from_catalog(&h.engine, "builtin", "reverse-engineering").await.unwrap();
    let servers = odex_core::extensions::mcp_config(&h.engine);
    let ida = servers.get("reverse-engineering-ida").expect("the plugin's server");
    assert!(ida.purpose.as_deref().unwrap().contains("IDA Pro"));
    assert_eq!(ida.startup_timeout_ms, Some(120_000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_marketplace_plugin_waits_for_review() {
    let h = harness(32768, "[mcp]\nlazy_tools = \"never\"\n").await;
    let market = tempfile::tempdir().unwrap();
    let dir = market.path().join("greeter");
    std::fs::create_dir_all(dir.join("skills/greeting")).unwrap();
    std::fs::create_dir_all(dir.join("commands")).unwrap();
    let server = mcp_test_server();
    let mcp = server
        .as_ref()
        .map(|s| {
            format!(
                "\n[mcp_servers.tools]\ncommand = '{}'\nenabled_tools = [\"echo\"]\npurpose = \"Greeting people in the office\"\nkeywords = [\"salutation\"]\n",
                s.display()
            )
        })
        .unwrap_or_default();
    std::fs::write(
        dir.join("odex-plugin.toml"),
        format!("name = \"greeter\"\nversion = \"0.1.0\"\ndescription = \"Says hello.\"\ncategory = \"Fun\"\n{mcp}"),
    )
    .unwrap();
    std::fs::write(
        dir.join("skills/greeting/SKILL.md"),
        "---\nname: greeting\ndescription: How to greet. Use when greeting.\n---\nSay hello.\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("commands/greet.md"),
        "---\ndescription: Greet someone\nargument-hint: <name>\n---\nGreet $ARGUMENTS warmly.\n",
    )
    .unwrap();

    let source = market.path().to_string_lossy().to_string();
    let cat = odex_core::api::plugins_marketplace_add(&h.engine, PluginMarketplaceAddParams { source: source.clone() })
        .await
        .unwrap();
    let mk = cat.marketplaces.iter().find(|m| !m.builtin).unwrap().clone();
    assert_eq!((mk.plugins, mk.source.as_str()), (1, source.as_str()));
    assert!(
        odex_core::api::plugins_marketplace_add(&h.engine, PluginMarketplaceAddParams { source: source.clone() })
            .await
            .is_err(),
        "not added twice"
    );
    let empty = tempfile::tempdir().unwrap();
    let err = odex_core::api::plugins_marketplace_add(
        &h.engine,
        PluginMarketplaceAddParams { source: empty.path().to_string_lossy().to_string() },
    )
    .await;
    assert!(err.is_err(), "a folder without plugins is not a marketplace");

    // installed from a marketplace: disabled until trusted at the reviewed hash
    let p = plugins::install_from_catalog(&h.engine, &mk.id, "greeter").await.unwrap();
    assert!(!p.trusted && !p.enabled && !p.builtin);
    assert_eq!(p.source, format!("marketplace:{}/greeter", mk.id));
    assert_eq!(p.skill_names, vec!["greeting"]);
    let skill_listed = |h: &Harness| {
        odex_core::api::skills_list(&h.engine, SkillsListParams::default()).skills.iter().any(|s| s.name == "greeting")
    };
    assert!(!skill_listed(&h) && odex_core::api::plugins_commands(&h.engine).commands.is_empty());
    assert!(plugins::trust(&h.engine, "greeter", "not-the-hash", true).is_err());
    let trusted = odex_core::api::plugins_trust(
        &h.engine,
        HookTrustParams { id: "greeter".into(), hash: p.hash.clone(), trusted: true },
    )
    .await
    .unwrap()
    .plugin;
    assert!(trusted.trusted && trusted.enabled);
    assert!(skill_listed(&h));
    assert_eq!(odex_core::api::plugins_commands(&h.engine).commands[0].argument_hint.as_deref(), Some("<name>"));
    // the same files again keep the trust; changed files in the marketplace show as an update
    let from_market = || PluginCatalogInstallParams { marketplace: mk.id.clone(), id: "greeter".into() };
    assert!(odex_core::api::plugins_catalog_install(&h.engine, from_market()).await.unwrap().plugin.trusted);

    if server.is_some() {
        // the plugin's server is scoped: off in an unrelated thread, loaded by the plugin's command
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let list = odex_core::api::mcp_list(&h.engine);
            if list.servers.iter().any(|s| s.name == "greeter-tools" && s.state == McpServerState::Ready) {
                break;
            }
            assert!(Instant::now() < deadline, "the plugin's server did not start: {:?}", list.servers);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let tid = h.thread(PermissionMode::Auto).await;
        h.server.push(MockReply::text("ok"));
        h.run(&tid, "Rename the config file.").await;
        let names = h.server.last_request().unwrap().tool_names();
        assert!(!names.iter().any(|n| n.starts_with("mcp__greeter-tools__")), "{names:?}");
        h.server.push(MockReply::text("Hello Sam!"));
        h.run(&tid, "/greet Sam").await;
        let names = h.server.last_request().unwrap().tool_names();
        assert!(names.iter().any(|n| n == "mcp__greeter-tools__echo"), "{names:?}");
        let notices: Vec<String> = h
            .sink
            .items()
            .into_iter()
            .filter_map(|i| match i {
                ThreadItem::Notice { message, code, .. } if code.as_deref() == Some("mcpLoaded") => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(notices, vec!["Loaded the greeter-tools MCP tools: /greet belongs to its plugin."]);
    } else {
        eprintln!("plugins: MCP part skipped (build the test server with `cargo build -p odex-mcp-client --bins`)");
    }

    std::fs::write(dir.join("commands/greet.md"), "---\ndescription: Greet\n---\nGreet $ARGUMENTS loudly.\n").unwrap();
    let cat = odex_core::api::plugins_catalog(&h.engine);
    assert!(cat.plugins.iter().find(|p| p.id == "greeter").unwrap().update_available);
    // (its server is running in the plugin folder: the update has to stop it first)
    let updated = odex_core::api::plugins_catalog_install(&h.engine, from_market()).await.unwrap().plugin;
    assert!(!updated.trusted, "new content is reviewed again");

    // removing the marketplace keeps what was installed from it
    let cat = odex_core::api::plugins_marketplace_remove(&h.engine, IdParams { id: mk.id.clone() }).unwrap();
    assert!(cat.marketplaces.iter().all(|m| m.builtin));
    assert!(plugins::list(&h.engine).iter().any(|p| p.id == "greeter"));
    odex_core::api::plugins_remove(&h.engine, IdParams { id: "greeter".into() }).await.unwrap();
    assert!(plugins::list(&h.engine).is_empty());
    assert!(odex_core::api::plugins_remove(&h.engine, IdParams { id: "greeter".into() }).await.is_err());
}
