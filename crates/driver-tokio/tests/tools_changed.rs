//! A restored chat whose tools changed, end to end: a real `FileStore` in
//! a folder of the test's own, the real relay, and the fake adapter as
//! Claude's, so it's sent CAF's instructions as Claude is.

mod common;

use std::path::{Path, PathBuf};

use caf_core::agent::{AgentSpec, EnvChange, SpawnCommand};
use caf_core::chat::{ChatState, ItemKind, NoAppData, NoAppItems, Note, UserMessage};
use caf_core::ids::{ChatId, Shelf};
use caf_core::mcp::{self, AppListing};
use caf_core::profiles::{Builtin, ProfileChoice};
use caf_core::save::{RestoreChat, Saved};
use caf_core::tool::{CafTool, ToolNamed, Tools};
use caf_core::{Chat, OpenChat};
use caf_driver_tokio::{AppTools, Caf, ChatHandle, Done, Relay, Running, tool};
use caf_save::{FileStore, Store};
use serde_json::{Value, json};

use common::{Dir, PATIENCE, config_for, end_turn, host, picture, prompt, say, until};

/// The shelf the chat is kept on.
const SHELF: &str = "work";

/// What the app tells the agent, in the run that gives it instructions.
const APP_SAYS: &str = "Trim only the clips the user names.";

/// Version 1's input to trim_clip.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct ClipV1 {
    /// The clip.
    clip: u64,
}

/// Version 2's: version 1's, and a length.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct ClipV2 {
    /// The clip.
    clip: u64,
    /// Its new length, in seconds.
    seconds: f64,
}

/// The app's tools as version `version` of the app has them: trim_clip,
/// whose input and description version 2 changed.
fn app(version: u32) -> AppTools {
    let tools = AppTools::new();
    let tools = match version {
        1 => tools.with(
            tool("trim_clip", |_call, input: ClipV1| async move {
                Done::answer(format!("Trimmed clip {}", input.clip))
            })
            .called("Trim a clip")
            .describe("Trims a clip."),
        ),
        _ => tools.with(
            tool("trim_clip", |_call, input: ClipV2| async move {
                Done::answer(format!("Trimmed clip {} to {}s", input.clip, input.seconds))
            })
            .called("Trim a clip")
            .describe("Trims a clip to a length in seconds."),
        ),
    };
    tools.unwrap()
}

/// The tools the chat is given: CAF's Read and the app's trim_clip, so
/// it's served TaskStop too.
fn tools() -> Tools {
    Tools::caf([CafTool::Read]).and_app(["trim_clip"])
}

/// The fake, offered as Claude, running `script` with its record in
/// `record`: so it's sent CAF's instructions in `_meta`, as Claude is.
fn claude(script: &Path, record: &Path) -> AgentSpec {
    let mut command = SpawnCommand::new(caf_fake_agent::binary());
    command.env = vec![
        EnvChange::Set(caf_fake_agent::SCRIPT_VAR.into(), script.into()),
        EnvChange::Set(caf_fake_agent::RECORD_VAR.into(), record.into()),
    ];
    AgentSpec::command(
        "claude",
        command,
        ProfileChoice::Builtin(Builtin::ClaudeAgentAcp),
    )
}

/// Starts as Claude's adapter does, at the version its profile was
/// checked at, able to resume sessions.
fn claude_handshake() -> Vec<Value> {
    vec![
        json!({"on": {"fallback": true, "do": [{"respond": {"error": {"code": -32601, "message": "Method not found"}}}]}}),
        json!({"wait": {"method": "initialize"}}),
        json!({"respond": {"result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}}}, "agentInfo": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.98.0"}}}}),
    ]
}

/// The first run's adapter: opens session `s1`, lists CAF's tools as
/// Claude does as a session opens, and answers one prompt.
fn first_script(dir: &Dir) -> PathBuf {
    let mut steps = claude_handshake();
    steps.extend([
        json!({"wait": {"method": "session/new"}}),
        json!({"respond": {"result": {"sessionId": "s1"}}}),
    ]);
    steps.extend(listing());
    steps.extend([prompt(), say("s1", "Hello there"), end_turn()]);
    dir.script("first.jsonl", &steps)
}

/// Starts CAF's server and lists its tools, as Claude does as a session
/// opens, new or resumed.
fn listing() -> [Value; 2] {
    [
        json!({"mcp_start": {"discover": true, "expect": {"result": {"serverInfo": {"name": "caf"}}}, "timeout": 30000}}),
        json!({"mcp_list": {"expect": ["Read", "TaskStop", "trim_clip"], "timeout": 30000}}),
    ]
}

/// A later run's adapter: resumes `s1`, lists CAF's tools, and answers one
/// prompt.
fn resuming_script(dir: &Dir, run: u32) -> PathBuf {
    let mut steps = claude_handshake();
    steps.extend([
        json!({"wait": {"method": "session/resume", "expect": {"params": {"sessionId": "s1"}}}}),
        json!({"respond": {"result": {}}}),
    ]);
    steps.extend(listing());
    steps.extend([prompt(), say("s1", "Again"), end_turn()]);
    dir.script(&format!("resuming-{run}.jsonl"), &steps)
}

/// The fake's record of run `run`, one JSON value a line.
fn record(dir: &Dir, run: u32) -> Vec<Value> {
    let text =
        std::fs::read_to_string(dir.path(&format!("record-{run}.jsonl"))).unwrap_or_default();
    (text.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The tool `name` as CAF's server listed it to the fake of run `run`.
fn listed(dir: &Dir, run: u32, name: &str) -> Value {
    let tools = (record(dir, run).iter())
        .find_map(|line| {
            line["mcp_received"]["message"]["result"]["tools"]
                .as_array()
                .cloned()
        })
        .unwrap_or_else(|| panic!("the fake of run {run} listed its tools"));
    (tools.into_iter())
        .find(|tool| tool["name"] == name)
        .unwrap_or_else(|| panic!("{name} was listed in run {run}"))
}

/// Run `run` of CAF, with version `version` of the app's tools and the
/// fake following `script`, keeping chats in a `FileStore` in `dir`.
fn start(dir: &Dir, run: u32, version: u32, script: &Path) -> (Caf, Running) {
    let record = dir.path(&format!("record-{run}.jsonl"));
    let mut config = config_for(host(), vec![claude(script, &record)]);
    config.store = Some(Box::new(FileStore::new(dir.path("chats"))));
    config.tools.relay = Relay::Command(SpawnCommand::new(caf_fake_agent::binary()));
    config.tools.folder = Some(dir.path("s"));
    config.tools.app = app(version);
    Caf::start(config)
}

/// Shuts CAF down and waits for its task to end.
async fn stop(caf: &Caf, running: Running) {
    let done = tokio::time::timeout(PATIENCE, async {
        caf.shutdown().await;
        running.await;
    })
    .await;
    assert!(done.is_ok(), "shutting down took too long");
}

/// Sends `text` to `chat`, and waits for its turn to finish: the chat
/// then.
async fn send(chat: &ChatHandle, text: &str) -> Chat {
    let mut watch = chat.watch();
    let turns = picture(chat).await.turns.len();
    chat.send(UserMessage::text(text)).await.unwrap();
    until(chat, &mut watch, text, |chat| {
        chat.turns.len() > turns
            && common::finished(chat)
            && matches!(chat.state, ChatState::Open { .. })
    })
    .await
}

/// Restores `chat` in run `run`, with version `version` of the app's
/// tools, sends it a message, and shuts down: the chat as it was then.
async fn restored(
    dir: &Dir,
    chat: ChatId,
    run: u32,
    version: u32,
    instructions: Option<&str>,
) -> Chat {
    let (caf, running) = start(dir, run, version, &resuming_script(dir, run));
    let mut restore = RestoreChat::new(chat, Shelf(SHELF.into())).with_tools(tools());
    restore.instructions = instructions.map(str::to_owned);
    let handle = caf.restore(restore).await.unwrap();
    let now = send(&handle, "Again").await;
    assert_no_check_failed(dir, run);
    stop(&caf, running).await;
    now
}

/// Panics if the fake of run `run` found what it was sent wasn't what its
/// script expected.
fn assert_no_check_failed(dir: &Dir, run: u32) {
    let record = record(dir, run);
    let failed = (record.iter()).find(|line| line.get("failed").is_some());
    assert!(failed.is_none(), "the fake's check failed: {record:#?}");
}

/// The chat as it's saved now, read back from the store.
fn saved(dir: &Dir, chat: ChatId) -> Saved {
    let mut store = FileStore::new(dir.path("chats"));
    let shelf = Shelf(SHELF.into());
    let stored = store.load(&shelf, chat).unwrap();
    store.release(&shelf, chat);
    caf_save::decode::<NoAppItems, NoAppData>(&stored.snapshot, &stored.journal).unwrap()
}

/// The system prompt the fake of run `run` was sent as it opened or
/// resumed its session.
fn system_prompt(dir: &Dir, run: u32) -> String {
    let record = record(dir, run);
    let opened = (record.iter())
        .map(|line| &line["received"])
        .find(|message| message["method"] == "session/new" || message["method"] == "session/resume")
        .unwrap_or_else(|| panic!("a session opened: {record:#?}"));
    let prompt = &opened["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"];
    prompt.as_str().expect("a system prompt").to_owned()
}

/// What the agent is told of trim_clip in a note in `prompt`, read as
/// JSON, if it is.
fn told_of_trim(prompt: &str) -> Option<Value> {
    let opening = r#"<tool name="mcp__caf__trim_clip">"#;
    let (_, after) = prompt.split_once(opening)?;
    let (json, _) = after.split_once("</tool>")?;
    Some(serde_json::from_str(json).expect("its definition is JSON"))
}

/// trim_clip's definition as version `version` of the app lists it, as
/// the note gives it: its title, description and input's schema.
fn trim_now(version: u32) -> Value {
    let listings: Vec<AppListing> = app(version).specs().iter().map(AppListing::from).collect();
    let listed = &mcp::listing(&[], &listings)[0];
    json!({
        "title": listed["title"],
        "description": listed["description"],
        "inputSchema": listed["inputSchema"],
    })
}

/// The notes in the chat that its tools changed, in order.
fn tools_changed(chat: &Chat) -> Vec<(Vec<ToolNamed>, Vec<ToolNamed>)> {
    (chat.turns.iter())
        .flat_map(|turn| &turn.items)
        .filter_map(|item| match &item.kind {
            ItemKind::Note(Note::ToolsChanged { changed, removed }) => {
                Some((changed.clone(), removed.clone()))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_chat_whose_app_tool_changed_tells_the_agent_and_the_user() {
    let dir = Dir::new();

    // Run 1, with version 1: the session is shown each tool as it's
    // listed, and CAF keeps the fingerprint of each.
    let (caf, running) = start(&dir, 1, 1, &first_script(&dir));
    let mut open = OpenChat::new("claude", &dir.0).with_tools(tools());
    open.shelf = Some(Shelf(SHELF.into()));
    let chat = caf.open_chat(open).await.unwrap();
    let id = chat.id;
    let first = send(&chat, "Hi").await;
    assert_no_check_failed(&dir, 1);
    stop(&caf, running).await;
    assert!(
        tools_changed(&first).is_empty(),
        "a new session gets no note"
    );
    assert!(
        !system_prompt(&dir, 1).contains("have changed"),
        "nor does its agent: {}",
        system_prompt(&dir, 1)
    );
    let given = saved(&dir, id)
        .given
        .expect("what the session was given is kept");
    let names: Vec<&str> = given.tools.keys().map(String::as_str).collect();
    assert_eq!(names, ["Read", "TaskStop", "trim_clip"]);
    for name in names {
        let kept = &given.tools[name];
        let print = mcp::fingerprint(&listed(&dir, 1, name));
        assert_eq!(kept.first, print, "{name} as it was listed");
        assert_eq!(kept.last, kept.first, "{name}");
    }

    // Run 2, with version 2, and instructions of the app's: the agent is
    // given trim_clip as it is now, between CAF's paragraph and the app's,
    // and the user told it changed.
    let second = restored(&dir, id, 2, 2, Some(APP_SAYS)).await;
    let prompt = system_prompt(&dir, 2);
    let note = "The tools caf-test gives you have changed since this conversation began.";
    let at = |text: &str| {
        (prompt.find(text)).unwrap_or_else(|| panic!("{text:?} is in the prompt: {prompt}"))
    };
    assert_eq!(at("You are working inside caf-test"), 0, "CAF's own first");
    assert!(
        at("Answer in Markdown.") < at(note) && at(note) < at(APP_SAYS),
        "CAF's paragraph, then the note, then the app's: {prompt}"
    );
    assert!(prompt.ends_with(APP_SAYS), "{prompt}");
    assert_eq!(told_of_trim(&prompt), Some(trim_now(2)), "{prompt}");
    assert_ne!(trim_now(2), trim_now(1), "version 2 differs");
    assert!(
        !prompt.contains(r#"<tool name="mcp__caf__Read">"#)
            && !prompt.contains(r#"<tool name="mcp__caf__TaskStop">"#),
        "only what changed is given: {prompt}"
    );
    let changed = vec![ToolNamed::new("trim_clip", "Trim a clip")];
    assert_eq!(tools_changed(&second), [(changed.clone(), Vec::new())]);
    let given = saved(&dir, id).given.expect("kept");
    let trim = &given.tools["trim_clip"];
    assert_eq!(
        trim.first,
        mcp::fingerprint(&listed(&dir, 1, "trim_clip")),
        "what the session first had stays"
    );
    assert_eq!(
        trim.last,
        mcp::fingerprint(&listed(&dir, 2, "trim_clip")),
        "what it was served last is version 2, as it was listed"
    );
    assert_ne!(trim.last, trim.first, "version 2 differs");

    // Run 3, with version 2 still: the agent is told again, as it holds
    // version 1 still, but the user isn't, as nothing changed since.
    let third = restored(&dir, id, 3, 2, None).await;
    let prompt = system_prompt(&dir, 3);
    assert_eq!(told_of_trim(&prompt), Some(trim_now(2)), "{prompt}");
    assert_eq!(
        tools_changed(&third),
        [(changed, Vec::new())],
        "only the note said before"
    );
    let given = saved(&dir, id).given.expect("kept");
    assert_eq!(
        given.tools["trim_clip"].last,
        mcp::fingerprint(&listed(&dir, 3, "trim_clip")),
        "{given:#?}"
    );
}
