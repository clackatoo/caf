//! Skills, end to end: the app's skills in a folder of the test's own,
//! the real relay, and the fake adapter as Claude's, so it's sent CAF's
//! system prompt as Claude is, with the listing of the chat's skills.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use caf_core::OpenChat;
use caf_core::agent::{AgentSpec, EnvChange, SpawnCommand};
use caf_core::chat::{Chat, ItemKind, Starter, UserMessage};
use caf_core::profiles::{Builtin, ProfileChoice};
use caf_core::skill::{SkillInfo, SkillSource};
use caf_core::tool::{Action, ToolStatus};
use caf_core::viewer::{FromViewer, ToViewer};
use caf_driver_tokio::viewer::{ViewerRules, serve};
use caf_driver_tokio::{Caf, ChatHandle, Relay, Running, Skills};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use common::{Dir, PATIENCE, config_for, end_turn, host, prompt, say, until};

/// The app's skill `review`: what the model is told of it, and its body.
const REVIEW: &str = "---\nname: review\ndescription: Reviews a change.\nargument-hint: \"[file]\"\n---\nReview $ARGUMENTS with care.\n";

/// The fake, offered as Claude, running `script` with its record in the
/// test's folder: so it's sent CAF's system prompt, as Claude is.
fn claude(dir: &Dir, script: &Path) -> AgentSpec {
    let mut command = SpawnCommand::new(caf_fake_agent::binary());
    command.env = vec![
        EnvChange::Set(caf_fake_agent::SCRIPT_VAR.into(), script.into()),
        EnvChange::Set(
            caf_fake_agent::RECORD_VAR.into(),
            dir.path("record.jsonl").into(),
        ),
    ];
    AgentSpec::command(
        "claude",
        command,
        ProfileChoice::Builtin(Builtin::ClaudeAgentAcp),
    )
}

/// Starts as Claude's adapter does, opens session `s1`, and starts CAF's
/// server, which lists only Skill, then does `steps`.
fn script(dir: &Dir, steps: &[Value]) -> PathBuf {
    let mut all = vec![
        json!({"on": {"fallback": true, "do": [{"respond": {"error": {"code": -32601, "message": "Method not found"}}}]}}),
        json!({"wait": {"method": "initialize"}}),
        json!({"respond": {"result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}}}, "agentInfo": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.98.0"}}}}),
        json!({"wait": {"method": "session/new"}}),
        json!({"respond": {"result": {"sessionId": "s1"}}}),
        json!({"mcp_start": {"discover": true, "expect": {"result": {"serverInfo": {"name": "caf"}}}, "timeout": 30000}}),
        json!({"mcp_list": {"expect": ["Skill"], "timeout": 30000}}),
    ];
    all.extend_from_slice(steps);
    all.push(json!({"note": "done"}));
    dir.script("script.jsonl", &all)
}

/// A test's CAF, with the skill `review` in a folder of the test's.
struct Skilled {
    dir: Dir,
    /// The folder the chat works in.
    work: PathBuf,
    caf: Caf,
    running: Option<Running>,
}

impl Skilled {
    /// CAF with the fake following the `steps` given the skill's folder,
    /// after its handshake.
    fn start(steps: impl FnOnce(&Path) -> Vec<Value>) -> Self {
        let dir = Dir::new();
        let work = dir.path("work");
        std::fs::create_dir_all(&work).unwrap();
        let skill = dir.path("skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), REVIEW).unwrap();
        let path = script(&dir, &steps(&skill));
        let mut config = config_for(host(), vec![claude(&dir, &path)]);
        config.tools.relay = Relay::Command(SpawnCommand::new(caf_fake_agent::binary()));
        config.tools.folder = Some(dir.path("s"));
        config.skills = Skills::new().folder(dir.path("skills"));
        let (caf, running) = Caf::start(config);
        Self {
            dir,
            work,
            caf,
            running: Some(running),
        }
    }

    /// The skill's folder.
    fn review(&self) -> PathBuf {
        self.dir.path("skills/review")
    }

    /// What the agent is given of `review`, given `args`.
    fn loaded(&self, args: &str) -> String {
        loaded(&self.review(), args)
    }

    /// Opens a chat with no tools but its skills, all of the app's.
    async fn open(&self) -> ChatHandle {
        let open = OpenChat::new("claude", &self.work);
        self.caf.open_chat(open).await.unwrap()
    }

    /// Sends `text` to `chat`, and waits for its turn to finish.
    async fn send(&self, chat: &ChatHandle, text: &str) -> Chat {
        let mut watch = chat.watch();
        chat.send(UserMessage::text(text)).await.unwrap();
        until(chat, &mut watch, text, |now| {
            now.turns.iter().any(|turn| {
                matches!(&turn.starter, Starter::User(message) if message.parts == UserMessage::text(text).parts)
                    && turn.life == caf_core::chat::TurnLife::Finished
            })
        })
        .await
    }

    /// The fake's record.
    fn record(&self) -> Vec<Value> {
        self.dir.record()
    }

    /// Waits for the fake's script to end, or a check of it to fail.
    async fn script_done(&self) {
        let ended = tokio::time::timeout(PATIENCE, async {
            loop {
                let record = self.record();
                if let Some(failed) = record.iter().find(|line| line.get("failed").is_some()) {
                    panic!("the fake's check failed: {failed}");
                }
                if record.iter().any(|line| line["note"] == "done") {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(ended.is_ok(), "the script didn't end: {:#?}", self.record());
    }

    /// The texts of the prompts the agent was sent, in order.
    fn prompts(&self) -> Vec<String> {
        (self.record().iter())
            .filter(|line| line["received"]["method"] == "session/prompt")
            .map(|line| {
                (line["received"]["params"]["prompt"]
                    .as_array()
                    .unwrap()
                    .iter())
                .filter_map(|block| block["text"].as_str())
                .collect()
            })
            .collect()
    }

    /// The system prompt the fake was sent as its session opened.
    fn system_prompt(&self) -> String {
        let record = self.record();
        let opened = (record.iter())
            .map(|line| &line["received"])
            .find(|message| message["method"] == "session/new")
            .unwrap_or_else(|| panic!("a session opened: {record:#?}"));
        let prompt = &opened["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"];
        prompt.as_str().expect("a system prompt").to_owned()
    }

    async fn shut_down(mut self) {
        common::shut_down(&self.caf, self.running.take().unwrap()).await;
    }
}

/// What the agent is given of `review`, in `folder`, given `args`.
fn loaded(folder: &Path, args: &str) -> String {
    format!(
        "Base directory for this skill: {}\n\nReview {args} with care.",
        folder.display()
    )
}

/// What `review` is, as the core and viewers know it.
fn review_info(folder: PathBuf) -> SkillInfo {
    SkillInfo::new("review", "Reviews a change.", SkillSource::Folder(folder))
        .with_argument_hint("[file]")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_model_is_told_of_the_chats_skills_and_uses_one_with_skill() {
    let skilled = Skilled::start(|folder| {
        vec![
            prompt(),
            json!({"mcp_call": {"tool": "Skill", "arguments": {"skill": "review", "args": "lib.rs"}, "tool_use_id": "k1", "report": "s1", "as": "k1"}}),
            json!({"mcp_await": {"to": "k1", "expect": {"result": {"isError": false, "content": [{"type": "text", "text": loaded(folder, "lib.rs")}]}}, "timeout": 30000}}),
            json!({"mcp_call": {"tool": "Skill", "arguments": {"skill": "reveiw"}, "tool_use_id": "k2", "report": "s1", "as": "k2"}}),
            json!({"mcp_await": {"to": "k2", "expect": {"result": {"isError": true, "content": [{"type": "text", "text": "Unknown skill: reveiw. Did you mean review?"}]}}, "timeout": 30000}}),
            say("s1", "Reviewed."),
            end_turn(),
        ]
    });

    let chat = skilled.open().await;
    let done = skilled.send(&chat, "Review lib.rs").await;
    skilled.script_done().await;
    let system = skilled.system_prompt();
    assert!(
        system.contains(
            "The following skills are available for use with the Skill tool:\n\n- review: Reviews a change."
        ),
        "{system}"
    );
    let calls: Vec<_> = (done.turns.iter().flat_map(|turn| &turn.items))
        .filter_map(|item| match &item.kind {
            ItemKind::Tool(call) => Some(&**call),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2, "{calls:#?}");
    assert_eq!(calls[0].title, "Use skill review");
    assert_eq!(
        calls[0].action,
        Some(Action::UseSkill {
            skill: "review".to_owned()
        })
    );
    assert_eq!(calls[0].status, ToolStatus::Done);
    assert_eq!(calls[1].status, ToolStatus::Failed);
    assert_eq!(
        chat.skills().await.unwrap(),
        [review_info(skilled.review())]
    );
    skilled.shut_down().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_starting_with_a_skills_name_sends_the_skill_kept_as_typed() {
    let skilled = Skilled::start(|_| {
        vec![
            prompt(),
            say("s1", "Reviewed."),
            end_turn(),
            prompt(),
            say("s1", "Plain."),
            end_turn(),
        ]
    });
    let chat = skilled.open().await;
    let done = skilled.send(&chat, "  /review main.rs").await;
    let after = skilled.send(&chat, "/nothing here").await;
    skilled.script_done().await;
    assert_eq!(
        skilled.prompts(),
        [
            format!(
                "The user ran the review skill: /review main.rs\n\n{}",
                skilled.loaded("main.rs")
            ),
            "/nothing here".to_owned(),
        ]
    );
    // Kept as typed, marked with the skill it ran.
    let message = sent(&done, "  /review main.rs");
    assert_eq!(message.skill.as_deref(), Some("review"));
    assert_eq!(sent(&after, "/nothing here").skill, None);
    skilled.shut_down().await;
}

/// The message the user typed as `text`, as `chat` keeps it: the turn
/// it started is found by its words, as CAF may add turns of its own.
fn sent<'a>(chat: &'a Chat, text: &str) -> &'a UserMessage {
    (chat.turns.iter())
        .find_map(|turn| match &turn.starter {
            Starter::User(message) if message.parts == UserMessage::text(text).parts => {
                Some(message)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("a turn {text:?} started: {chat:#?}"))
}

/// A viewer, said hello to.
async fn viewer(caf: &Caf) -> (mpsc::Sender<FromViewer>, mpsc::Receiver<ToViewer>) {
    let (to, from_viewer) = mpsc::channel(16);
    let (to_viewer, from) = mpsc::channel(64);
    tokio::spawn(serve(
        caf.clone(),
        Arc::new(ViewerRules::default()),
        from_viewer,
        to_viewer,
    ));
    to.send(FromViewer::Hello { min: 1, max: 1 }).await.unwrap();
    (to, from)
}

/// The next skills a viewer is told of, passing over anything else.
async fn next_skills(
    from: &mut mpsc::Receiver<ToViewer>,
) -> (caf_core::ids::ChatId, Vec<SkillInfo>) {
    tokio::time::timeout(PATIENCE, async {
        loop {
            match from.recv().await.expect("the viewer's link is open") {
                ToViewer::Skills { chat, skills } => return (chat, skills),
                _ => continue,
            }
        }
    })
    .await
    .expect("skills in time")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn viewers_are_told_a_chats_skills_as_theyre_read_and_once_welcomed() {
    let skilled = Skilled::start(|_| vec![prompt(), say("s1", "Hi."), end_turn()]);
    let (_early, mut early) = viewer(&skilled.caf).await;
    let chat = skilled.open().await;
    skilled.send(&chat, "Hello").await;
    let expected = (chat.id, vec![review_info(skilled.review())]);
    assert_eq!(next_skills(&mut early).await, expected);
    // A viewer that comes later is told them right after it's welcomed.
    let (_late, mut late) = viewer(&skilled.caf).await;
    let mut before = Vec::new();
    let skills = tokio::time::timeout(PATIENCE, async {
        loop {
            match late.recv().await.unwrap() {
                ToViewer::Skills { chat, skills } => return (chat, skills),
                other => before.push(other),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(skills, expected);
    // Only the welcome, and the lists that come with it, come first.
    assert!(
        matches!(before.first(), Some(ToViewer::Welcome { .. })),
        "{before:#?}"
    );
    assert!(
        (before.iter().skip(1))
            .all(|each| matches!(each, ToViewer::Agents(_) | ToViewer::Saved(_))),
        "{before:#?}"
    );
    skilled.script_done().await;
    skilled.shut_down().await;
}
