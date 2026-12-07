//! Skills: reading a chat's as its session is about to open, waiting for
//! them at most `skills_read`, telling the model of them, serving Skill,
//! and the user's `/name`.

use serde_json::{Value, json};

use super::harness::{Script, assert_has, host, sent, with};
use super::served::{called, kind, the_tool, told};
use super::serving::caf_server;
use super::{CHAT, PROC, SESSION, claude_init, default_modes};
use crate::chat::UserMessage;
use crate::core::OpenChat;
use crate::event::{Event, SkillEvent, ToolEvent};
use crate::ids::{ChatId, SkillRequest};
use crate::skill::{SkillChoice, SkillInfo, SkillLoad, SkillProblem, SkillSource};
use crate::tool::{CafTool, Piece, Text, Tools};

/// CAF's own instructions to a chat whose only tool is Skill.
const OWN_SKILL: &str = "You are working inside caf-test, the app the user is talking to you in. \
    caf-test gives you the tool Skill, to use skills. You have no other tools of your own: you \
    can't read or change files, run commands or browse the web, except through tools caf-test \
    gives you. Answer in Markdown.";

/// CAF's own instructions to a chat with no tools.
const OWN: &str = "You are working inside caf-test, the app the user is talking to you in. You \
    have no tools of your own: you can't read or change files, run commands or browse the web, \
    except through tools caf-test gives you. Answer in Markdown.";

/// The listing of [`catalogue`] in the system prompt: only the skills the
/// model may use, and can be.
const LISTING: &str = "The following skills are available for use with the Skill tool:\n\n\
    - review: Reviews a change.\n\
    - notes: Takes notes.";

/// What the tests' skill `review` loads as.
const REVIEW: &str = "Base directory for this skill: /skills/review\n\nRead the diff.";

/// A chat's skills: one for anyone, one only the user may use, one only
/// the model may, and one that can't be used.
fn catalogue() -> Vec<SkillInfo> {
    vec![
        SkillInfo::new("review", "Reviews a change.", SkillSource::Embedded)
            .with_argument_hint("[file]"),
        SkillInfo::new(
            "deploy",
            "Deploys the app.",
            SkillSource::Folder("/skills/deploy".into()),
        )
        .user_only(),
        SkillInfo::new(
            "notes",
            "Takes notes.",
            SkillSource::Personal("/home/me/.agents/skills/notes".into()),
        )
        .model_only(),
        SkillInfo::new("broken", "", SkillSource::Folder("/skills/broken".into()))
            .with_problem(SkillProblem::NoDescription),
    ]
}

impl Script {
    /// The tools driver says how it serves CAF's tools, the app having
    /// given places to find skills.
    fn serving_skills(&mut self) -> Vec<Value> {
        self.event(Event::Serving(super::serving().with_skills()))
    }

    /// The tools driver read `chat`'s skills, as `request` asked.
    fn skills_read(
        &mut self,
        request: SkillRequest,
        skills: Result<Vec<SkillInfo>, String>,
    ) -> Vec<Value> {
        self.event(Event::Skills {
            chat: CHAT,
            event: SkillEvent::Read { request, skills },
        })
    }

    /// The tools driver loaded one of the chat's skills, as `request`
    /// asked.
    fn skill_loaded(&mut self, request: SkillRequest, load: SkillLoad) -> Vec<Value> {
        self.event(Event::Skills {
            chat: CHAT,
            event: SkillEvent::Loaded { request, load },
        })
    }
}

/// The tools driver's one directive in `out` of `kind`, such as
/// `ReadSkills`.
fn the_directive(out: &[Value], kind: &str) -> Value {
    let found: Vec<Value> = (told(out).into_iter())
        .filter(|each| each["type"] == kind)
        .map(|each| each["value"].clone())
        .collect();
    assert_eq!(found.len(), 1, "one {kind} in {out:#?}");
    found[0].clone()
}

/// The request a directive quotes.
fn request_of(directive: &Value) -> SkillRequest {
    SkillRequest(directive["request"].as_u64().expect("a request"))
}

/// The system prompt a session was opened with.
fn system_prompt(open: &Value) -> Value {
    open["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"].clone()
}

/// Opens a Claude chat as `open` says, with the app's skills, answering
/// its adapter: what that gave out, asking for its skills.
fn opening(script: &mut Script, open: OpenChat) -> Vec<Value> {
    script.serving_skills();
    assert_eq!(script.open(open).0, Ok(CHAT));
    script.answers(PROC, 1000, &claude_init())
}

/// A Claude chat with no tools of its own and [`catalogue`]'s skills, its
/// session open as [`SESSION`].
fn with_skills() -> Script {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Ok(catalogue()));
    let new = sent(&out, "session/new")["id"].as_u64().expect("an id");
    script.answers(
        PROC,
        new,
        &json!({ "modes": default_modes(), "sessionId": SESSION }),
    );
    script
}

/// The JSON of a user's message as it's recorded.
fn user_starter(text: &str, skill: Option<&str>) -> Value {
    json!({ "type": "User", "value": { "parts": [{ "type": "Text", "value": text }], "skill": skill } })
}

#[test]
fn a_chats_skills_are_read_before_its_session_opens_and_the_model_told_of_them() {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    // The session waits for them.
    assert!(
        with(&out, "write")
            .iter()
            .all(|each| each["message"]["method"] != "session/new")
    );
    let read = the_directive(&out, "ReadSkills");
    assert_eq!(
        read,
        json!({
            "chat": CHAT, "request": read["request"], "cwd": "/work",
            "choice": { "type": "All" }, "trust_project": false,
        })
    );
    assert_eq!(script.core.skills(CHAT), Some(&[][..]));
    let out = script.skills_read(request_of(&read), Ok(catalogue()));
    assert_eq!(script.core.skills(CHAT), Some(&catalogue()[..]));
    // A chat with skills is served Skill, though it's given no other tool.
    assert_eq!(
        told(&out),
        [json!({ "type": "Serve", "value": {
            "chat": CHAT, "tools": [{ "type": "Skill" }], "app": [], "cwd": "/work",
            "instructions": "caf-test's tool Skill, to use skills.",
        } })]
    );
    let new = sent(&out, "session/new");
    assert_eq!(new["params"]["mcpServers"], json!([caf_server(CHAT)]));
    assert_eq!(system_prompt(&new), format!("{OWN_SKILL}\n\n{LISTING}"));
    assert_eq!(script.core.skills(ChatId::from_number(4242)), None);
}

#[test]
fn the_listing_comes_after_cafs_tools_and_before_the_apps_instructions() {
    let mut script = Script::new(host());
    let mut open = OpenChat::new("claude", "/work")
        .with_tools(Tools::caf([CafTool::Read]).and_app(["word_count"]));
    open.instructions = Some("Be brief.".to_owned());
    let out = opening(&mut script, open);
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Ok(catalogue()));
    // Skill comes last of CAF's tools.
    assert_eq!(
        the_directive(&out, "Serve")["tools"],
        json!([{ "type": "Read" }, { "type": "TaskStop" }, { "type": "Skill" }])
    );
    let prompt = system_prompt(&sent(&out, "session/new"));
    let prompt = prompt.as_str().expect("a prompt");
    assert!(
        prompt.contains(
            "caf-test gives you tools to read files (Read), stop background tasks \
             (TaskStop) and use skills (Skill), in the folder you're working in, and tools of \
             its own (word_count)"
        ),
        "{prompt}"
    );
    assert!(
        prompt.ends_with(&format!("Answer in Markdown.\n\n{LISTING}\n\nBe brief.")),
        "{prompt}"
    );
}

#[test]
fn skill_beside_the_apps_tools_alone_is_named_with_them() {
    let mut script = Script::new(host());
    let open = OpenChat::new("claude", "/work").with_tools(Tools::none().and_app(["word_count"]));
    let out = opening(&mut script, open);
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Ok(catalogue()));
    assert_eq!(
        the_directive(&out, "Serve")["instructions"],
        "caf-test's own tools (word_count), TaskStop to stop their background tasks, and Skill \
         to use skills."
    );
    assert!(
        (system_prompt(&sent(&out, "session/new"))
            .as_str()
            .expect("a prompt"))
        .contains(
            "caf-test gives you tools of its own (word_count), TaskStop to stop their background \
             tasks, and Skill to use skills, asking the user's leave where they must."
        )
    );
}

#[test]
fn a_chat_whose_skills_the_model_cant_use_isnt_served_skill() {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let only_users = catalogue().into_iter().skip(1).take(1).collect();
    let out = script.skills_read(request, Ok(only_users));
    assert!(told(&out).is_empty(), "{out:#?}");
    let new = sent(&out, "session/new");
    assert_eq!(new["params"]["mcpServers"], json!([]));
    assert_eq!(system_prompt(&new), OWN);
    // The user may still run it.
    assert_eq!(script.core.skills(CHAT).map(<[_]>::len), Some(1));
}

#[test]
fn skills_arent_read_for_an_app_with_none_nor_a_chat_that_uses_none() {
    // An app that gave no places to find them.
    let mut script = Script::new(host());
    script.serving();
    script
        .open(OpenChat::new("claude", "/work"))
        .0
        .expect("opened");
    let out = script.answers(PROC, 1000, &claude_init());
    assert!(told(&out).is_empty(), "{out:#?}");
    sent(&out, "session/new");
    // A chat that uses none.
    let mut script = Script::new(host());
    let open =
        OpenChat::new("claude", "/work").with_tools(Tools::none().with_skills(SkillChoice::None));
    let out = opening(&mut script, open);
    assert!(told(&out).is_empty(), "{out:#?}");
    assert_eq!(system_prompt(&sent(&out, "session/new")), OWN);
}

#[test]
fn the_read_says_which_skills_and_whether_the_project_is_trusted() {
    let mut script = Script::new(host());
    let open = OpenChat::new("claude", "/work")
        .with_tools(Tools::none().with_skills(SkillChoice::only(["review", "gone"])))
        .trusting_project();
    let out = opening(&mut script, open);
    assert_has(
        &the_directive(&out, "ReadSkills"),
        &json!({
            "choice": { "type": "Only", "value": ["review", "gone"] },
            "trust_project": true,
        }),
    );
}

#[test]
fn skills_not_read_in_time_open_the_session_without_them_and_the_chat_says_so() {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    let request = request_of(&the_directive(&out, "ReadSkills"));
    script.at(2999);
    assert!(with(&script.woken(), "write").is_empty());
    script.at(3000);
    let out = script.woken();
    let new = sent(&out, "session/new");
    assert_eq!(new["params"]["mcpServers"], json!([]));
    assert_eq!(system_prompt(&new), OWN);
    script.answers(
        PROC,
        new["id"].as_u64().expect("an id"),
        &json!({ "modes": default_modes(), "sessionId": SESSION }),
    );
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [{ "starter": { "type": "Caf" }, "items": [{ "kind": { "type": "Note", "value": {
            "type": "SkillsUnread", "value": { "why": "reading them took longer than 3 s" },
        } } }] }] }),
    );
    // What comes after is too late: nothing changes.
    let out = script.skills_read(request, Ok(catalogue()));
    assert!(told(&out).is_empty(), "{out:#?}");
    assert_eq!(script.core.skills(CHAT), Some(&[][..]));
    assert_eq!(with(&out, "report")[0]["report"], "Debug");
}

#[test]
fn skills_that_cant_be_read_open_the_session_without_them_and_the_chat_says_why() {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Err("the skills folder is gone".to_owned()));
    assert!(told(&out).is_empty(), "{out:#?}");
    assert_eq!(system_prompt(&sent(&out, "session/new")), OWN);
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [{ "items": [{ "kind": { "type": "Note", "value": {
            "type": "SkillsUnread", "value": { "why": "the skills folder is gone" },
        } } }] }] }),
    );
}

#[test]
fn skills_are_read_again_each_time_the_session_opens() {
    let mut script = with_skills();
    // The agent loses the session as the next message goes.
    script.send(CHAT, "hi").0.expect("sent");
    let out = script.fails(
        PROC,
        1002,
        &json!({ "code": -32002, "message": "Resource not found: sess-1" }),
    );
    let read = the_directive(&out, "ReadSkills");
    assert!(
        with(&out, "write")
            .iter()
            .all(|each| each["message"]["method"] != "session/new")
    );
    // Read again, the skills are gone: so is Skill, and CAF's server.
    let out = script.skills_read(request_of(&read), Ok(Vec::new()));
    assert_eq!(
        told(&out),
        [json!({ "type": "Unserve", "value": { "chat": CHAT } })]
    );
    // The session is resumed, and told Skill is gone.
    let resume = sent(&out, "session/resume");
    assert_eq!(resume["params"]["mcpServers"], json!([]));
    let prompt = system_prompt(&resume);
    let prompt = prompt.as_str().expect("a prompt");
    assert!(prompt.starts_with(&format!("{OWN}\n\n")), "{prompt}");
    assert!(
        prompt
            .ends_with("These tools are no longer available, so don't call them: mcp__caf__Skill."),
        "{prompt}"
    );
    assert_eq!(script.core.skills(CHAT), Some(&[][..]));
}

#[test]
fn a_skill_call_runs_unasked_titled_with_the_skill() {
    let mut script = with_skills();
    script.send(CHAT, "review it").0.expect("sent");
    let input = json!({ "skill": "review", "args": "src/main.rs" });
    let out = script.tool(1, called(CafTool::Skill, input.clone(), Some("toolu_1")));
    assert!(with(&out, "decide").is_empty(), "no one's asked: {out:#?}");
    assert_eq!(
        told(&out),
        [json!({ "type": "Run", "value": {
            "call": 1, "action": { "type": "UseSkill", "value": { "skill": "review" } }, "input": input,
        } })]
    );
    assert_has(
        &the_tool(&script),
        &json!({
            "title": "Use skill review", "kind": kind("Read"), "status": kind("Running"),
            "decision": { "type": "NotAsked" },
        }),
    );
    script.tool(
        1,
        ToolEvent::Finished {
            done: true,
            pieces: vec![Piece::Text(Text::new(REVIEW))],
            folder: None,
            notice: None,
            item: None,
        },
    );
    assert_eq!(the_tool(&script)["status"], kind("Done"));
}

#[test]
fn a_message_that_runs_a_skill_is_sent_with_it_and_kept_as_typed() {
    let mut script = with_skills();
    let (turn, out) = script.send(CHAT, "  /review src/main.rs  ");
    let turn = turn.expect("sent");
    // Loaded first: nothing goes to the agent yet, and the message is as
    // typed, marked once the skill loads.
    assert!(with(&out, "write").is_empty(), "{out:#?}");
    assert_eq!(
        script.chat(CHAT)["turns"][0]["starter"],
        user_starter("  /review src/main.rs  ", None)
    );
    let load = the_directive(&out, "LoadSkill");
    assert_eq!(
        load,
        json!({ "chat": CHAT, "request": load["request"], "name": "review", "args": "src/main.rs" })
    );
    let out = script.skill_loaded(
        request_of(&load),
        SkillLoad::Loaded {
            text: REVIEW.to_owned(),
        },
    );
    assert_eq!(
        sent(&out, "session/prompt")["params"]["prompt"],
        json!([{ "type": "text", "text": format!(
            "The user ran the review skill: /review src/main.rs\n\n{REVIEW}"
        ) }])
    );
    let turns = &script.chat(CHAT)["turns"];
    let sent_turn = (turns.as_array().into_iter().flatten())
        .find(|each| each["id"] == turn.0)
        .expect("the turn");
    assert_eq!(
        sent_turn["starter"],
        user_starter("  /review src/main.rs  ", Some("review"))
    );
    assert_eq!(sent_turn["life"], kind("Running"));
}

#[test]
fn a_message_sent_before_the_chats_skills_are_read_still_runs_one() {
    let mut script = Script::new(host());
    let out = opening(&mut script, OpenChat::new("claude", "/work"));
    let request = request_of(&the_directive(&out, "ReadSkills"));
    // Sent while they're read: it waits, as any message does.
    let (_, out) = script.send(CHAT, "/review");
    assert!(told(&out).is_empty(), "{out:#?}");
    let out = script.skills_read(request, Ok(catalogue()));
    let new = sent(&out, "session/new")["id"].as_u64().expect("an id");
    let out = script.answers(
        PROC,
        new,
        &json!({ "modes": default_modes(), "sessionId": SESSION }),
    );
    let load = the_directive(&out, "LoadSkill");
    assert_eq!(load["name"], "review");
    let out = script.skill_loaded(
        request_of(&load),
        SkillLoad::Loaded {
            text: REVIEW.to_owned(),
        },
    );
    assert_eq!(
        sent(&out, "session/prompt")["params"]["prompt"][0]["text"],
        format!("The user ran the review skill: /review\n\n{REVIEW}")
    );
    assert_eq!(
        script.chat(CHAT)["turns"][0]["starter"],
        user_starter("/review", Some("review"))
    );
}

#[test]
fn a_slash_word_that_isnt_one_of_the_users_skills_is_sent_as_typed() {
    let mut script = with_skills();
    // `notes` is the model's alone, and `nothing` no skill at all.
    for (n, text) in ["/notes today", "/nothing here"].into_iter().enumerate() {
        let (_, out) = script.send(CHAT, text);
        assert!(told(&out).is_empty(), "{out:#?}");
        let prompt = sent(&out, "session/prompt");
        assert_eq!(
            prompt["params"]["prompt"],
            json!([{ "type": "text", "text": text }])
        );
        assert_eq!(
            script.chat(CHAT)["turns"][n]["starter"],
            user_starter(text, None)
        );
        let id = prompt["id"].as_u64().expect("an id");
        script.answers(PROC, id, &json!({ "stopReason": "end_turn" }));
    }
}

#[test]
fn only_caf_marks_a_message_with_a_skill() {
    let mut script = with_skills();
    let message = UserMessage {
        parts: vec![crate::chat::Part::Text("hello".to_owned())],
        skill: Some("review".to_owned()),
    };
    let (_, out) = script.send_message(CHAT, message);
    assert!(told(&out).is_empty(), "{out:#?}");
    assert_eq!(
        script.chat(CHAT)["turns"][0]["starter"],
        user_starter("hello", None)
    );
}

#[test]
fn a_skill_that_cant_be_loaded_fails_its_turn_and_nothing_is_sent() {
    let mut script = with_skills();
    let (first, out) = script.send(CHAT, "/deploy now");
    let load = request_of(&the_directive(&out, "LoadSkill"));
    let (second, _) = script.send(CHAT, "then this");
    let out = script.skill_loaded(load, SkillLoad::Gone);
    // The next message goes on.
    assert_eq!(
        sent(&out, "session/prompt")["params"]["prompt"],
        json!([{ "type": "text", "text": "then this" }])
    );
    let turns = script.chat(CHAT)["turns"].clone();
    assert_eq!(turns[0]["id"], first.expect("sent").0);
    assert_eq!(
        turns[0]["life"],
        json!({ "type": "Failed", "value": {
            "reason": { "type": "SkillUnavailable", "value": { "skill": "deploy", "why": { "type": "Missing" } } },
            "agent_said": null, "remedy": null,
        } })
    );
    assert_eq!(turns[1]["id"], second.expect("sent").0);
    // Each way a load can fail says why; one that may pass offers sending
    // it again.
    let again = json!({ "type": "SendAgain" });
    for (load, why, remedy) in [
        (
            SkillLoad::Unusable(SkillProblem::ShellLines),
            json!({ "type": "ShellLines" }),
            Value::Null,
        ),
        (
            SkillLoad::Failed("permission denied".to_owned()),
            json!({ "type": "Unreadable", "value": "permission denied" }),
            again.clone(),
        ),
        (
            SkillLoad::Unknown { suggestion: None },
            json!({ "type": "Missing" }),
            Value::Null,
        ),
    ] {
        let mut script = with_skills();
        let (_, out) = script.send(CHAT, "/review");
        let request = request_of(&the_directive(&out, "LoadSkill"));
        let out = script.skill_loaded(request, load);
        assert!(with(&out, "write").is_empty(), "{out:#?}");
        let failed = &script.chat(CHAT)["turns"][0]["life"]["value"];
        assert_eq!(failed["reason"]["value"]["why"], why);
        assert_eq!(failed["remedy"], remedy);
    }
}

#[test]
fn a_skill_not_loaded_in_time_fails_its_turn() {
    let mut script = with_skills();
    script.at(100);
    let (_, out) = script.send(CHAT, "/review");
    let request = request_of(&the_directive(&out, "LoadSkill"));
    script.at(3100);
    let out = script.woken();
    assert!(with(&out, "write").is_empty(), "{out:#?}");
    let failed = script.chat(CHAT)["turns"][0]["life"]["value"].clone();
    assert_eq!(
        failed["reason"],
        json!({ "type": "SkillUnavailable", "value": { "skill": "review", "why": {
            "type": "TooSlow", "value": { "ms": 3000 },
        } } })
    );
    assert_eq!(failed["remedy"], json!({ "type": "SendAgain" }));
    assert_eq!(
        SkillProblem::TooSlow { ms: 3000 }.words(),
        "it took longer than 3 s to load"
    );
    // The load that comes after is too late.
    let out = script.skill_loaded(
        request,
        SkillLoad::Loaded {
            text: REVIEW.to_owned(),
        },
    );
    assert!(with(&out, "write").is_empty(), "{out:#?}");
    assert_eq!(with(&out, "report")[0]["report"], "Debug");
}

#[test]
fn a_message_stopped_while_its_skill_loads_is_never_sent() {
    let mut script = with_skills();
    let (_, out) = script.send(CHAT, "/review");
    let request = request_of(&the_directive(&out, "LoadSkill"));
    script.stop(CHAT).0.expect("stopped");
    assert_eq!(script.chat(CHAT)["turns"][0]["life"], kind("Stopped"));
    let out = script.skill_loaded(
        request,
        SkillLoad::Loaded {
            text: REVIEW.to_owned(),
        },
    );
    assert!(with(&out, "write").is_empty(), "{out:#?}");
    // The next one that runs it loads it afresh.
    let (_, out) = script.send(CHAT, "/review again");
    assert_ne!(request_of(&the_directive(&out, "LoadSkill")), request);
}

/// Opens a chat with the app's skills, its read asked for: the request.
fn reading(script: &mut Script) -> SkillRequest {
    let out = opening(script, OpenChat::new("claude", "/work"));
    request_of(&the_directive(&out, "ReadSkills"))
}

#[test]
fn a_chat_stopped_while_its_skills_are_read_reads_them_again_as_it_opens_again() {
    let mut script = Script::new(host());
    let first = reading(&mut script);
    script.stop(CHAT).0.expect("stopped");
    // Its answer is too late, and asks nothing.
    let out = script.skills_read(first, Ok(catalogue()));
    assert!(told(&out).is_empty(), "{out:#?}");
    // A message soon after opens it again, and its skills are read again.
    script.at(1000);
    let (_, out) = script.send(CHAT, "/review");
    let again = request_of(&the_directive(&out, "ReadSkills"));
    assert_ne!(again, first);
    // The first read's time passing changes nothing.
    script.at(3000);
    let out = script.woken();
    assert!(with(&out, "write").is_empty(), "{out:#?}");
    let out = script.skills_read(again, Ok(catalogue()));
    let new = sent(&out, "session/new");
    assert_eq!(system_prompt(&new), format!("{OWN_SKILL}\n\n{LISTING}"));
    let out = script.answers(
        PROC,
        new["id"].as_u64().expect("an id"),
        &json!({ "modes": default_modes(), "sessionId": SESSION }),
    );
    assert_eq!(the_directive(&out, "LoadSkill")["name"], "review");
    assert!(
        !script.chat(CHAT).to_string().contains("SkillsUnread"),
        "no note of skills unread"
    );
}

#[test]
fn skills_read_for_a_session_that_never_opened_are_read_again() {
    let mut script = Script::new(host());
    let first = reading(&mut script);
    let out = script.skills_read(first, Ok(catalogue()));
    let new = sent(&out, "session/new")["id"].as_u64().expect("an id");
    // The agent refuses the session: the chat is lost.
    script.fails(PROC, new, &json!({ "code": -32603, "message": "no" }));
    // Opened again, it reads them afresh.
    let (_, out) = script.send(CHAT, "hi");
    assert_ne!(request_of(&the_directive(&out, "ReadSkills")), first);
}

#[test]
fn a_session_gone_and_opened_new_uses_the_skills_just_read() {
    let mut script = Script::new(host());
    let mut open = OpenChat::new("claude", "/work");
    open.session = crate::core::SessionChoice::Continue(crate::ids::AgentSessionId("old".into()));
    let out = opening(&mut script, open);
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Ok(catalogue()));
    let resume = sent(&out, "session/resume")["id"].as_u64().expect("an id");
    let out = script.fails(
        PROC,
        resume,
        &json!({ "code": -32002, "message": "Resource not found: old" }),
    );
    // A new one, at once, with the same skills: they aren't read twice.
    assert!(told(&out).is_empty(), "{out:#?}");
    assert_eq!(
        system_prompt(&sent(&out, "session/new")),
        format!("{OWN_SKILL}\n\n{LISTING}")
    );
}

#[test]
fn skills_are_never_listed_to_a_chat_not_served_skill() {
    let mut script = Script::new(host());
    // A relay whose command can't be sent as it is: ACP gives an MCP
    // server no folder to start in.
    let mut serving = super::serving().with_skills();
    serving.relay.cwd = Some("/opt/app".into());
    script.event(Event::Serving(serving));
    assert_eq!(script.open(OpenChat::new("claude", "/work")).0, Ok(CHAT));
    let out = script.answers(PROC, 1000, &claude_init());
    let request = request_of(&the_directive(&out, "ReadSkills"));
    let out = script.skills_read(request, Ok(catalogue()));
    assert_eq!(with(&out, "report")[0]["report"], "Warn");
    let new = sent(&out, "session/new");
    assert_eq!(new["params"]["mcpServers"], json!([]));
    assert_eq!(system_prompt(&new), OWN);
}

#[test]
fn an_app_cant_give_a_chat_skill_itself() {
    let mut script = Script::new(host());
    script.serving();
    let open = OpenChat::new("claude", "/work").with_tools(Tools::caf([CafTool::Skill]));
    let (chat, out) = script.open(open);
    assert_eq!(chat, Ok(CHAT));
    assert!(told(&out).is_empty(), "nothing served: {out:#?}");
    // It's dropped, and said so.
    assert!(
        with(&out, "report")
            .iter()
            .any(|each| each["report"] == "Debug"
                && each["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("Skill"))),
        "{out:#?}"
    );
    let out = script.answers(PROC, 1000, &claude_init());
    let new = sent(&out, "session/new");
    assert_eq!(new["params"]["mcpServers"], json!([]));
    assert_eq!(system_prompt(&new), OWN);
}

#[test]
fn a_chat_choosing_skills_from_an_app_with_none_is_warned_of() {
    let mut script = Script::new(host());
    script.serving();
    let open = OpenChat::new("claude", "/work")
        .with_tools(Tools::none().with_skills(SkillChoice::only(["review"])));
    let warned = |out: &[Value]| {
        with(out, "report").iter().any(|each| {
            each["report"] == "Warn"
                && each["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("skills"))
        })
    };
    // An open refused for something else warns of nothing.
    let mut refused = open.clone();
    refused.instructions = Some("x".repeat(crate::core::sessions::MOST_INSTRUCTIONS + 1));
    let (chat, out) = script.open(refused);
    assert!(chat.is_err());
    assert!(!warned(&out), "{out:#?}");
    let (chat, out) = script.open(open);
    assert_eq!(chat, Ok(CHAT));
    assert!(warned(&out), "{out:#?}");
}

#[test]
fn a_chat_stopped_while_its_skills_are_read_asks_for_them_again_at_once() {
    let mut script = Script::new(host());
    let first = reading(&mut script);
    script.stop(CHAT).0.expect("stopped");
    // Sent again before the first read answers: they're asked for again.
    let (_, out) = script.send(CHAT, "/review");
    assert_ne!(request_of(&the_directive(&out, "ReadSkills")), first);
}
