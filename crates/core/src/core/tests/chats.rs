//! What a chat holds as the agent works, what the host may send it, and
//! what viewers read of it.

use serde_json::{Value, json};

use super::harness::{FIRST, Script, agents, assert_has, host, includes, render, sent, with};
use super::{CHAT, PROC, SESSION, claude_init};
use crate::agent::{EnvChange, McpServer, SpawnCommand};
use crate::change::{Change, Read};
use crate::chat::{Part, UserMessage};
use crate::core::{Core, OpenChat, Refused};
use crate::event::{AgentEvent, Event, Exit};
use crate::ids::{ChangeNo, ChatId, ItemId};
use crate::settings::SettingChoice;

fn words(text: &str) -> serde_json::Value {
    json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } })
}

#[test]
fn the_harness_checks_what_it_says_it_does() {
    assert!(includes(
        &json!({ "a": [1, 2], "b": 3 }),
        &json!({ "a": [1, 2] })
    ));
    assert!(!includes(&json!({ "a": [1, 2] }), &json!({ "a": [1] })));
    assert!(!includes(&json!({ "a": 1 }), &json!({ "b": 1 })));
}

#[test]
fn words_thinking_and_tools_become_items_in_order() {
    let mut script = Script::with_claude();
    script.send(CHAT, "go").0.expect("sent");
    script.at(10);
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "Let me look" } }));
    script.at(20);
    script.update(PROC, SESSION, &words("Looking."));
    script.at(30);
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read lib.rs", "kind": "read", "status": "pending", "rawInput": { "path": "lib.rs" } }));
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress" }));
    script.at(40);
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "rawOutput": "fn main() {}" }));
    script.update(PROC, SESSION, &words("Found it."));
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "image", "data": "aGk=", "mimeType": "image/png" } }));
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "usage_update", "used": 5000, "size": 200_000, "cost": { "amount": 0.25, "currency": "USD" } }));
    let wall = |ms: i64| json!({ "type": "At", "value": 1_800_000_000_000_i64 + ms });
    assert_has(
        &script.chat(CHAT),
        &json!({
            "usage": { "used": 5000, "size": 200_000, "cost": { "amount": 0.25, "currency": "USD" } },
            "turns": [{ "items": [
                { "kind": { "type": "Thinking", "value": "Let me look" }, "window": { "end": wall(20) } },
                { "kind": { "type": "Words", "value": "Looking." }, "window": { "end": wall(30) } },
                { "kind": { "type": "Tool", "value": { "title": "Read lib.rs", "kind": { "type": "Read" }, "status": { "type": "Done" }, "input": { "path": "lib.rs" }, "result": [{ "type": "Text", "value": { "text": "fn main() {}", "cut": null } }] } }, "window": { "end": wall(40) } },
                { "kind": { "type": "Words", "value": "Found it." } },
                { "kind": { "type": "Unknown", "value": { "what": "agent_message_chunk" } } }
            ] }]
        }),
    );
}

#[test]
fn thinking_isnt_kept_for_a_host_that_doesnt_show_it() {
    let mut host = host();
    host.shows.thinking = false;
    let mut script = Script::new(host);
    script.open_claude();
    script.send(CHAT, "go").0.expect("sent");
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "hmm" } }));
    assert_eq!(script.chat(CHAT)["turns"][0]["items"], json!([]));
}

/// Thinking streams in pieces, as words do, into one item.
#[test]
fn thinking_streams_into_one_item_for_a_host_that_shows_it() {
    let mut host = host();
    host.shows.thinking = true;
    let mut script = Script::new(host);
    script.open_claude();
    script.send(CHAT, "go").0.expect("sent");
    for text in ["Let me", " look."] {
        script.update(PROC, SESSION, &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": text } }));
    }
    script.update(PROC, SESSION, &words("Done."));
    assert_eq!(
        script.chat(CHAT)["turns"][0]["items"]
            .as_array()
            .map(|items| items
                .iter()
                .map(|item| item["kind"].clone())
                .collect::<Vec<_>>()),
        Some(vec![
            json!({ "type": "Thinking", "value": "Let me look." }),
            json!({ "type": "Words", "value": "Done." }),
        ])
    );
}

/// While a message waits its turn, what the agent sends goes to the turn
/// it's working on, not the last.
#[test]
fn words_and_tools_go_to_the_running_turn_while_a_message_waits() {
    let mut script = Script::with_claude();
    script.send(CHAT, "first").0.expect("sent");
    script.send(CHAT, "second").0.expect("waiting");
    script.update(PROC, SESSION, &words("a"));
    script.update(PROC, SESSION, &words("b"));
    script.update(PROC, SESSION, &json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read lib.rs", "kind": "read", "status": "pending" }));
    script.update(
        PROC,
        SESSION,
        &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed" }),
    );
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [
            { "life": { "type": "Running" }, "items": [
                { "kind": { "type": "Words", "value": "ab" } },
                { "kind": { "type": "Tool", "value": { "status": { "type": "Done" } } } }
            ] },
            { "life": { "type": "Waiting" }, "items": [] }
        ] }),
    );
}

#[test]
fn what_the_agent_says_outside_a_prompt_is_a_turn_it_started() {
    let mut script = Script::with_claude();
    script.update(PROC, SESSION, &words("The build finished."));
    // Once a turn is open, a notice is kept in it.
    script.update(
        PROC,
        SESSION,
        &json!({ "sessionUpdate": "notice", "severity": "info", "title": "Task done" }),
    );
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [{
        "starter": { "type": "Agent" }, "life": { "type": "Running" },
        "items": [{ "kind": { "type": "Words", "value": "The build finished." } }, { "kind": { "type": "Unknown", "value": { "what": "notice", "raw": { "title": "Task done" } } } }]
    }] }),
    );
    script.send(CHAT, "thanks").0.expect("sent");
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [{ "starter": { "type": "Agent" }, "life": { "type": "Finished" } }, { "life": { "type": "Running" } }] }),
    );
}

#[test]
fn an_update_caf_cant_read_is_kept_as_it_came() {
    let mut script = Script::with_claude();
    script.send(CHAT, "go").0.expect("sent");
    let broken = json!({ "sessionUpdate": "tool_call", "toolCallId": 12 });
    script.update(PROC, SESSION, &broken);
    script.update(PROC, SESSION, &json!({ "no": "tag" }));
    assert_has(
        &script.chat(CHAT),
        &json!({ "turns": [{ "items": [
        { "kind": { "type": "Unknown", "value": { "what": "tool_call", "raw": broken } } },
        { "kind": { "type": "Unknown", "value": { "what": "session/update", "raw": { "no": "tag" } } } }
    ] }] }),
    );
}

#[test]
fn messages_wait_in_order_up_to_the_hosts_limit() {
    let mut host = host();
    host.limits.queued_messages = 2;
    let mut script = Script::new(host);
    script
        .open(OpenChat::new("claude", "/work"))
        .0
        .expect("opened");
    script.send(CHAT, "one").0.expect("waits");
    script.send(CHAT, "two").0.expect("waits");
    assert_eq!(script.send(CHAT, "three").0, Err(Refused::QueueFull));
    script.answers(PROC, 1000, &claude_init());
    let out = script.answers(
        PROC,
        1001,
        &json!({ "modes": super::default_modes(), "sessionId": SESSION }),
    );
    assert_has(
        &sent(&out, "session/prompt"),
        &json!({ "params": { "prompt": [{ "text": "one" }] } }),
    );
    let out = script.answers(PROC, 1002, &json!({ "stopReason": "end_turn" }));
    assert_has(
        &sent(&out, "session/prompt"),
        &json!({ "params": { "prompt": [{ "text": "two" }] } }),
    );
    script.answers(PROC, 1003, &json!({ "stopReason": "end_turn" }));
}

#[test]
fn the_host_is_refused_what_cant_be_done() {
    let mut script = Script::with_claude();
    assert_eq!(
        script.open(OpenChat::new("nobody", "/work")).0,
        Err(Refused::NoSuchAgent)
    );
    assert_eq!(
        script.open(OpenChat::new("claude", "work")).0,
        Err(Refused::RelativeFolder)
    );
    assert_eq!(
        script.send(ChatId::from_number(4242), "hi").0,
        Err(Refused::NoSuchChat)
    );
    let empty = UserMessage {
        parts: vec![],
        skill: None,
    };
    assert_eq!(
        script.send_message(CHAT, empty).0,
        Err(Refused::Unsupported)
    );
    let command = UserMessage {
        parts: vec![
            Part::Text("/compact".to_owned()),
            Part::Text("and this".to_owned()),
        ],
        skill: None,
    };
    assert_eq!(
        script.send_message(CHAT, command).0,
        Err(Refused::CommandNotAlone)
    );
    let (_, out) = script.send(CHAT, "/compact");
    assert_eq!(
        sent(&out, "session/prompt")["params"]["prompt"],
        json!([{ "type": "text", "text": "/compact" }])
    );
    script.answers(PROC, 1002, &json!({ "stopReason": "end_turn" }));
    script.close(CHAT).0.expect("closed");
    assert_eq!(
        script.set_setting(CHAT, SettingChoice::model("sonnet")).0,
        Err(Refused::Closed)
    );
}

#[test]
fn closing_an_unsaved_chat_archives_it_until_its_unarchived_or_sent_to() {
    let mut script = Script::with_claude();
    script.at(500);
    let out = script.close(CHAT).1;
    // Its adapter, which nothing else uses, is stopped.
    assert_eq!(with(&out, "close_input"), [json!({ "close_input": PROC })]);
    let archived = json!(super::harness::EPOCH + 500);
    assert_has(
        &script.chat(CHAT),
        &json!({ "state": { "type": "Closed" }, "archived": archived }),
    );
    let kinds = script.change_kinds(CHAT);
    assert_eq!(
        kinds[kinds.len() - 2..],
        ["State", "Archived"],
        "the state changes, then whether it's archived"
    );
    // Closing it again changes nothing, not even when.
    script.at(600);
    let (done_, out) = script.close(CHAT);
    done_.expect("closed");
    assert!(out.is_empty(), "{out:#?}");
    assert_eq!(script.chat(CHAT)["archived"], archived);

    // A message that can't go leaves it archived.
    let empty = UserMessage {
        parts: vec![],
        skill: None,
    };
    assert_eq!(
        script.send_message(CHAT, empty).0,
        Err(Refused::Unsupported)
    );
    assert_eq!(script.chat(CHAT)["archived"], archived);

    // Unarchived, it's idle, and its agent starts when a message is sent,
    // continuing its session.
    script.at(1000);
    let (done_, out) = script.unarchive(CHAT);
    done_.expect("unarchived");
    assert!(with(&out, "start").is_empty(), "no agent started");
    assert_has(
        &script.chat(CHAT),
        &json!({ "state": { "type": "Idle" }, "archived": null }),
    );
    let (turn, out) = script.send(CHAT, "Again");
    turn.expect("sent");
    // Once its old adapter, let go, is gone.
    assert!(with(&out, "start").is_empty(), "{out:#?}");
    script.agent(PROC, AgentEvent::Exited(Exit::Code(0)));
    script.agent(PROC, AgentEvent::OutputClosed);
    let out = script.agent(PROC, AgentEvent::Group { empty: true });
    let proc = with(&out, "start")[0]["start"].as_u64().expect("a process");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    let out = script.answers(proc, init, &claude_init());
    assert_eq!(sent(&out, "session/resume")["params"]["sessionId"], SESSION);

    // Closed again, a message sent to it unarchives it at once.
    script.at(2000);
    script.close(CHAT).0.expect("closed");
    assert_eq!(
        script.chat(CHAT)["archived"],
        json!(super::harness::EPOCH + 2000)
    );
    for event in [
        AgentEvent::Exited(Exit::Code(0)),
        AgentEvent::OutputClosed,
        AgentEvent::Group { empty: true },
    ] {
        script.agent(proc, event);
    }
    let (turn, out) = script.send(CHAT, "Once more");
    turn.expect("sent");
    assert_eq!(with(&out, "start").len(), 1, "its agent starts");
    assert_eq!(script.chat(CHAT)["archived"], Value::Null);
    assert_ne!(script.chat(CHAT)["state"], json!({ "type": "Closed" }));
}

#[test]
fn unarchiving_a_chat_of_its_own_adapter_gives_it_a_new_one_once_the_old_lets_its_session_go() {
    let mut per_chat = host();
    per_chat.grouping = crate::host::Grouping::PerChat;
    let mut script = Script::new(per_chat);
    script.open_claude();
    script.close(CHAT).0.expect("closed");
    // Sent to, it's unarchived as the message goes, so the turn and the
    // connection it's put on are numbered in the one command: they must
    // differ. Its old adapter, let go, still ends: a new one is started
    // for it, on a connection of its own.
    let (turn, out) = script.send(CHAT, "Again");
    let turn = turn.expect("sent");
    let proc = with(&out, "start")[0]["start"].as_u64().expect("a process");
    assert_ne!(proc, PROC);
    let conns = script.state()["conns"].clone();
    let mine: Vec<&Value> = (conns
        .as_object()
        .into_iter()
        .flat_map(|conns| conns.values()))
    .filter(|conn| conn["chats"] == json!([CHAT]))
    .collect();
    assert_eq!(mine.len(), 1, "{conns:#}");
    assert_eq!(mine[0]["only"], json!(CHAT));
    assert!(conns.get(turn.0.to_string()).is_none(), "{conns:#}");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    script.answers(proc, init, &claude_init());
    // Its session continues once the old adapter has let it go.
    for event in [
        AgentEvent::Exited(Exit::Code(0)),
        AgentEvent::OutputClosed,
        AgentEvent::Group { empty: true },
    ] {
        script.agent(PROC, event);
    }
    let resumed = (script.outs.iter().flatten())
        .filter(|directive| directive["write"] == json!(proc))
        .any(|directive| directive["message"]["method"] == "session/resume");
    assert!(resumed, "its session is continued on the new adapter");
}

#[test]
fn mcp_servers_go_with_the_session_unless_the_agent_cant_take_them() {
    let mut script = Script::new(super::harness::host());
    let mut open = OpenChat::new("claude", "/work");
    let mut command = SpawnCommand::new("/opt/tools/serve");
    command.args = vec!["--stdio".into()];
    command.env = vec![EnvChange::Set("TOKEN".into(), "t".into())];
    open.mcp_servers = vec![
        McpServer::Stdio {
            name: "tools".to_owned(),
            command,
        },
        McpServer::Http {
            name: "map".to_owned(),
            url: "http://localhost:9/mcp".to_owned(),
            headers: vec![("Auth".to_owned(), "x".to_owned())],
        },
    ];
    script.open(open.clone()).0.expect("opened");
    let out = script.answers(PROC, 1000, &claude_init());
    assert_eq!(
        sent(&out, "session/new")["params"]["mcpServers"],
        json!([
            { "name": "tools", "command": "/opt/tools/serve", "args": ["--stdio"], "env": [{ "name": "TOKEN", "value": "t" }] },
            { "type": "http", "name": "map", "url": "http://localhost:9/mcp", "headers": [{ "name": "Auth", "value": "x" }] }
        ])
    );

    open.agent = crate::ids::AgentName("plain".to_owned());
    let (chat, out) = script.open(open);
    let chat = chat.expect("opened");
    let plain = with(&out, "start")[0]["start"].as_u64().expect("started");
    let out = script.answers(plain, 1000, &super::plain_init(true));
    assert!(with(&out, "write").is_empty());
    assert_has(
        &script.chat(chat),
        &json!({ "state": { "type": "Lost", "value": { "reason": { "type": "Incompatible", "value": { "type": "HttpMcp" } } } } }),
    );
}

#[test]
fn viewers_read_changes_or_the_whole_chat() {
    let mut host = host();
    host.limits.kept_changes = 4;
    let mut script = Script::new(host);
    script
        .open(OpenChat::new("claude", "/work"))
        .0
        .expect("opened");
    // No changes yet: the whole chat, as of "before the first".
    let Some(Read::Picture { latest, .. }) = script.core.read(CHAT, None) else {
        panic!("a picture")
    };
    assert_eq!(latest, ChangeNo(999));
    script.answers(PROC, 1000, &claude_init());
    let out = script.answers(
        PROC,
        1001,
        &json!({ "modes": super::default_modes(), "sessionId": SESSION }),
    );
    assert_eq!(
        with(&out, "changed"),
        [json!({ "changed": CHAT, "latest": 1000 })]
    );
    let Some(Read::Changes(changes)) = script.core.read(CHAT, Some(ChangeNo(999))) else {
        panic!("changes")
    };
    assert!(
        matches!(changes, [one] if one.no == ChangeNo(1000) && matches!(one.change, Change::State(_)))
    );
    assert!(matches!(
        script.core.read(CHAT, Some(ChangeNo(1000))),
        Some(Read::Changes([]))
    ));

    script.send(CHAT, "go").0.expect("sent");
    for n in 0..5 {
        script.update(PROC, SESSION, &words(&format!("{n}")));
    }
    // Kept: the last 4, cut back once 5 are over.
    let Some(Read::Picture { latest, .. }) = script.core.read(CHAT, Some(ChangeNo(999))) else {
        panic!("too far behind")
    };
    let Some(Read::Changes(changes)) = script.core.read(CHAT, Some(ChangeNo(latest.0 - 2))) else {
        panic!("changes")
    };
    assert_eq!(changes.len(), 2);
    assert!(matches!(
        script.core.read(CHAT, Some(ChangeNo(latest.0 + 1))),
        Some(Read::Picture { .. })
    ));
    assert!(script.core.read(ChatId::from_number(1), None).is_none());
}

/// A change that doesn't fit its chat's record is a bug in the core, so
/// nothing outside can cause one: this one is made by hand. It fails a
/// debug assertion; in release, it's dropped, and reported when the call
/// ends, with what it said, capped. CI runs it in release too.
#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "doesn't fit"))]
fn a_change_that_doesnt_fit_is_dropped_and_reported() {
    // A bare core: a script's replay wouldn't have the change made by hand.
    let mut core: Core = Core::starting_ids_at(host(), agents(), FIRST);
    let now = crate::shape::now();
    let mut out = Vec::new();
    let chat = (core.open_chat(now, OpenChat::new("claude", "/work"), &mut out)).expect("opened");
    assert_eq!(chat, CHAT);
    let before = core.inspect();
    let said = format!("the agent's words{}", "!".repeat(10_000));
    core.record(
        chat,
        Change::Appended {
            item: ItemId(99),
            text: said,
        },
    );
    assert_eq!(
        core.inspect(),
        before,
        "the record and its changes are as they were"
    );
    out.clear();
    core.handle(now, Event::Woken, &mut out);
    let reports: Vec<_> = (out.iter().map(render))
        .filter(|each| includes(each, &json!({ "report": "Warn" })))
        .collect();
    assert_eq!(reports.len(), 1, "{out:#?}");
    let message = reports[0]["message"].as_str().expect("a message");
    assert!(message.starts_with("a bug in CAF"), "{message}");
    assert!(message.contains("NoItem"), "{message}");
    assert!(message.contains("Appended"), "{message}");
    assert!(message.contains("the agent's words"), "{message}");
    assert!(message.len() < 2000, "capped: {} bytes", message.len());
    assert!(with(&out.iter().map(render).collect::<Vec<_>>(), "changed").is_empty());
}

#[test]
fn connections_say_what_each_adapter_is_and_serves() {
    let mut script = Script::with_claude();
    let connections = script.core.connections();
    assert_eq!(connections.len(), 1);
    let one = &connections[0];
    assert_eq!(
        (one.id.0, &one.agent.0, &one.chats),
        (1001, &"claude".to_owned(), &vec![CHAT])
    );
    assert_eq!(
        one.profile.as_ref().map(|report| report.checked),
        Some(crate::profiles::Checked::Yes)
    );
    script.shutdown();
}

#[cfg(unix)]
#[test]
fn what_cant_be_sent_to_the_agent_exactly_is_refused() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let bad = || OsStr::from_bytes(b"/opt/\xff").to_owned();
    let mut script = Script::new(host());
    assert_eq!(
        script.open(OpenChat::new("claude", bad())).0,
        Err(Refused::Unsendable)
    );
    let with_server = |change: &dyn Fn(&mut SpawnCommand)| {
        let mut command = SpawnCommand::new("/opt/tools/serve");
        change(&mut command);
        let mut open = OpenChat::new("claude", "/work");
        open.mcp_servers = vec![McpServer::Stdio {
            name: "tools".to_owned(),
            command,
        }];
        open
    };
    let refused: [&dyn Fn(&mut SpawnCommand); 6] = [
        &|command| command.program = bad().into(),
        &|command| command.args = vec![bad()],
        &|command| command.env = vec![EnvChange::Set("X".into(), bad())],
        &|command| command.env = vec![EnvChange::Set(bad(), "x".into())],
        // ACP can only set variables, and has no folder for a server.
        &|command| command.env = vec![EnvChange::Remove("HOME".into())],
        &|command| command.cwd = Some("/tmp".into()),
    ];
    for change in refused {
        assert_eq!(script.open(with_server(change)).0, Err(Refused::Unsendable));
    }
    assert!(script.core.connections().is_empty(), "nothing was started");
}
