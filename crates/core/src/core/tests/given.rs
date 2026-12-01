//! What a chat's agent session was given of the tools CAF serves it, kept
//! with the chat, and what the agent and the user are told as the app
//! serves them differently from one run to the next.

use serde_json::{Value, json};

use super::harness::{Script, host, sent, with};
use super::{CHAT, SESSION, claude_init, default_modes};
use crate::core::OpenChat;
use crate::directive::StorageDirective;
use crate::event::{Event, StorageEvent};
use crate::ids::Shelf;
use crate::mcp::{AppListing, fingerprint, listing};
use crate::save::{Entry, RestoreChat, Saved};
use crate::tool::{AppToolSpec, CafTool, GivenTool, GivenTools, Hints, ToolNamed, Tools};

/// The shelf the chats are kept on.
const SHELF: &str = "work";

/// What the app tells the agent, after CAF's own instructions.
const APPS: &str = "Help with the user's clips.";

/// The opening of the note to the agent that its tools changed.
const CHANGED: &str = "The tools caf-test gives you have changed since this conversation began.";

/// The same, of a session that began before CAF kept what it was given.
const MAY_HAVE: &str =
    "The tools caf-test gives you may have changed since this conversation began.";

/// The app's tool `name`, doing what `description` says, its operation
/// one of `ops`.
fn tool(name: &str, description: &str, ops: &[&str]) -> AppToolSpec {
    AppToolSpec::new(name, title(name), Hints::default(), false).with_definition(
        description,
        json!({ "type": "object", "properties": { "op": { "enum": ops } }, "required": ["op"] }),
    )
}

/// The title of the app's tool `name`.
fn title(name: &str) -> String {
    format!("The {name} tool")
}

/// The app's tools in its first version: `word_count` and `trim_clip`.
fn v1() -> Vec<AppToolSpec> {
    vec![
        tool("word_count", "Counts words.", &["count"]),
        tool("trim_clip", "Trims a clip.", &["a", "b"]),
    ]
}

/// The second: `trim_clip` can do `c` too.
fn v2() -> Vec<AppToolSpec> {
    vec![
        tool("word_count", "Counts words.", &["count"]),
        tool("trim_clip", "Trims a clip.", &["a", "b", "c"]),
    ]
}

/// The third: `trim_clip` can do `d` as well.
fn v3() -> Vec<AppToolSpec> {
    vec![
        tool("word_count", "Counts words.", &["count"]),
        tool("trim_clip", "Trims a clip.", &["a", "b", "c", "d"]),
    ]
}

/// The tools a chat is given on a run serving `app`: Read, and all of
/// the app's.
fn tools(app: &[AppToolSpec]) -> Tools {
    Tools::caf([CafTool::Read]).and_app(app.iter().map(|tool| tool.name.clone()))
}

/// What a session that began given CAF's `caf` and the app's `app`, and
/// nothing since, has of them.
pub(super) fn record(caf: &[CafTool], app: &[AppToolSpec]) -> GivenTools {
    let app: Vec<AppListing> = app.iter().map(AppListing::from).collect();
    let mut given = GivenTools::default();
    for definition in listing(caf, &app) {
        let print = fingerprint(&definition);
        let name = definition["name"].as_str().expect("a name").to_owned();
        given
            .tools
            .insert(name, GivenTool::new(print.clone(), print));
    }
    given
}

/// The fingerprint of the app's tool `spec`, as it's listed.
fn print_of(spec: &AppToolSpec) -> crate::tool::Fingerprint {
    fingerprint(&listing(&[], &[AppListing::from(spec)])[0])
}

/// A core, as a run of the app serving its own tools `app`: one writing
/// no conformance fixtures, as a test's other cores are of its chat too.
fn run_of(app: &[AppToolSpec]) -> Script {
    let mut script = Script::new(host());
    script.without_fixtures();
    let mut serving = super::serving();
    serving.app_tools = app.to_vec();
    script.event(Event::Serving(serving));
    script
}

/// The notes in `script`'s chat, in order.
fn notes(script: &Script) -> Vec<Value> {
    let chat = script.chat(CHAT);
    (chat["turns"].as_array().expect("turns").iter())
        .flat_map(|turn| turn["items"].as_array().expect("items").clone())
        .filter(|item| item["kind"]["type"] == "Note")
        .map(|item| item["kind"]["value"].clone())
        .collect()
}

/// The note that the tools `changed` and `removed` changed.
fn tools_changed(changed: &[&str], removed: &[&str]) -> Value {
    let named = |names: &[&str]| -> Vec<ToolNamed> {
        (names.iter())
            .map(|name| ToolNamed::new(*name, title(name)))
            .collect()
    };
    serde_json::to_value(crate::chat::Note::ToolsChanged {
        changed: named(changed),
        removed: named(removed),
    })
    .expect("JSON")
}

/// Applies `entry` to `saved`, as a store reads a journal.
fn apply(saved: &mut Saved, entry: &Entry) {
    match entry {
        Entry::Change(change) => saved.chat.apply(change).expect("a journal entry fits"),
        Entry::Session(session) => saved.session.clone_from(session),
        Entry::Given(given) => saved.given.clone_from(given),
        Entry::Data(data) => saved.data = *data,
    }
}

/// Does the writes in `out` to `saved`, as a store would, answering each,
/// and those that answering them gives: those writes, in order.
fn store(script: &mut Script, saved: &mut Saved, out: &[Value]) -> Vec<Value> {
    let mut out = out.to_vec();
    let mut writes = Vec::new();
    while !out.is_empty() {
        let mut next = Vec::new();
        for directive in with(&out, "storage") {
            let work: StorageDirective =
                serde_json::from_value(directive["storage"].clone()).expect("storage work");
            let ticket = match work {
                StorageDirective::Snapshot {
                    ticket,
                    saved: whole,
                    ..
                } => {
                    *saved = *whole;
                    ticket
                }
                StorageDirective::Append {
                    ticket,
                    header,
                    entries,
                    ..
                } => {
                    saved.header = header;
                    entries.iter().for_each(|entry| apply(saved, entry));
                    ticket
                }
                _ => continue,
            };
            writes.push(directive["storage"].clone());
            next.extend(script.storage(ticket.0, StorageEvent::Done { written: 100 }));
        }
        out = next;
    }
    writes
}

/// A chat begun on a run serving `app`, given all of it, its session
/// new, as it's saved once it's written.
fn begun(app: &[AppToolSpec]) -> Saved {
    let mut script = run_of(app);
    let mut open = OpenChat::new("claude", "/work").with_tools(tools(app));
    open.shelf = Some(Shelf(SHELF.to_owned()));
    open.instructions = Some(APPS.to_owned());
    let (chat, out) = script.open(open);
    assert_eq!(chat, Ok(CHAT));
    let proc = with(&out, "start")[0]["start"].as_u64().expect("a process");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    let out = script.answers(proc, init, &claude_init());
    let new = sent(&out, "session/new");
    // A new session is told nothing of its tools changing.
    let prompt = new["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"]
        .as_str()
        .expect("a prompt");
    assert!(
        !prompt.contains("since this conversation began"),
        "{prompt}"
    );
    let id = new["id"].as_u64().expect("an id");
    script.answers(
        proc,
        id,
        &json!({ "modes": default_modes(), "sessionId": SESSION }),
    );
    assert_eq!(notes(&script), [] as [Value; 0]);
    script.at(1000);
    let out = script.woken();
    let mut saved = None;
    for directive in with(&out, "storage") {
        if directive["storage"]["type"] == "Snapshot" {
            saved = serde_json::from_value(directive["storage"]["value"]["saved"].clone()).ok();
        }
    }
    let mut saved: Saved = saved.expect("written whole");
    store(&mut script, &mut saved, &out);
    saved
}

/// What a chat's restore on a run serving `app` came to.
struct Reopened {
    /// The agent's system prompt, as its session was continued.
    prompt: String,
    /// The notes in the chat, once its session opened.
    notes: Vec<Value>,
    /// The chat as it's saved after.
    saved: Saved,
    /// What was written of it from as its session opened.
    writes: Vec<Value>,
    /// The core it was restored to, and its adapter's process.
    run: (Script, u64),
}

/// `saved` restored on a run serving `app`, given all of it, a message
/// sent, and its session continued: the test's conformance fixture.
fn reopened(saved: Saved, app: &[AppToolSpec]) -> Reopened {
    reopened_as(saved, app, tools(app), (true, false))
}

/// The same, restored again, writing no fixture.
fn reopened_again(saved: Saved, app: &[AppToolSpec]) -> Reopened {
    reopened_as(saved, app, tools(app), (false, false))
}

/// `saved` restored as [`reopened`] does, but given `given`, its core
/// writing the test's conformance fixture if `fixtures`. If `settled`,
/// it's written whole in this run before the message is sent, as a
/// restored chat's second write is: what changes as its session opens is
/// then added to its journal.
fn reopened_as(
    saved: Saved,
    app: &[AppToolSpec],
    given: Tools,
    (fixtures, settled): (bool, bool),
) -> Reopened {
    let mut script = Script::new(host());
    if !fixtures {
        script.without_fixtures();
    }
    let mut serving = super::serving();
    serving.app_tools = app.to_vec();
    script.event(Event::Serving(serving));
    let mut restore = RestoreChat::new(CHAT, Shelf(SHELF.to_owned())).with_tools(given);
    restore.instructions = Some(APPS.to_owned());
    let (restoring, out) = script.restore(restore);
    restoring.expect("restoring");
    let ticket = with(&out, "storage")[0]["storage"]["value"]["ticket"]
        .as_u64()
        .expect("a ticket");
    let mut kept = saved.clone();
    let out = script.storage(ticket, StorageEvent::Loaded(Box::new(saved)));
    store(&mut script, &mut kept, &out);
    if settled {
        for at in [1000, 2000] {
            script.set_data(CHAT).0.expect("set");
            script.at(at);
            let out = script.woken();
            store(&mut script, &mut kept, &out);
        }
    }
    // Nothing's said until the session opens: the notes it has are those
    // of earlier runs.
    let before = notes(&script).len();
    let out = script.send(CHAT, "Go on").1;
    store(&mut script, &mut kept, &out);
    let proc = with(&out, "start")[0]["start"].as_u64().expect("a process");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    let out = script.answers(proc, init, &claude_init());
    let resume = sent(&out, "session/resume");
    assert_eq!(resume["params"]["sessionId"], SESSION);
    let prompt = resume["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"]
        .as_str()
        .expect("a prompt")
        .to_owned();
    let id = resume["id"].as_u64().expect("an id");
    let out = script.answers(proc, id, &json!({ "modes": default_modes() }));
    let mut writes = store(&mut script, &mut kept, &out);
    let notes = notes(&script).split_off(before);
    script.at(5000);
    let out = script.woken();
    writes.extend(store(&mut script, &mut kept, &out));
    Reopened {
        prompt,
        notes,
        saved: kept,
        writes,
        run: (script, proc),
    }
}

/// CAF's own instructions to a chat given `app` on a run serving it.
fn own(app: &[AppToolSpec]) -> String {
    let names: Vec<String> = app.iter().map(|tool| tool.name.clone()).collect();
    crate::profiles::own_instructions("caf-test", &[CafTool::Read, CafTool::TaskStop], &names)
}

/// The note's line giving the app's tool `spec` whole, as the agent
/// calls it.
fn whole(spec: &AppToolSpec) -> String {
    let definition = json!({
        "title": spec.title,
        "description": spec.description,
        "inputSchema": spec.schema,
    });
    format!("<tool name=\"mcp__caf__{}\">{definition}</tool>", spec.name)
}

#[test]
fn a_new_session_records_every_tool_it_was_given_and_says_nothing() {
    let saved = begun(&v1());
    assert_eq!(
        saved.given,
        Some(record(&[CafTool::Read, CafTool::TaskStop], &v1()))
    );
}

#[test]
fn a_session_continued_with_nothing_changed_is_told_nothing() {
    let first = begun(&v1());
    let again = reopened(first.clone(), &v1());
    assert_eq!(again.prompt, format!("{}\n\n{APPS}", own(&v1())));
    assert_eq!(again.notes, [] as [Value; 0]);
    assert_eq!(again.saved.given, first.given);
}

#[test]
fn a_tool_changed_is_given_whole_to_the_agent_and_named_to_the_user() {
    let again = reopened(begun(&v1()), &v2());
    let trim = &v2()[1];
    // After CAF's own instructions, and before the app's.
    assert_eq!(
        again.prompt,
        format!(
            "{}\n\n{CHANGED} The definitions of them you were shown earlier in this \
             conversation are out of date: use the ones below instead, even where they \
             disagree with what you saw before, and don't tell the user something is \
             unavailable because an earlier definition lacked it.\n\n{}\n\n{APPS}",
            own(&v2()),
            whole(trim)
        )
    );
    assert!(again.prompt.contains(r#""enum":["a","b","c"]"#));
    assert_eq!(again.notes, [tools_changed(&["trim_clip"], &[])]);
    // Its first is as the session had it, its last as it's served now.
    let given = again.saved.given.expect("kept");
    let had = &given.tools["trim_clip"];
    assert_eq!(had.first, print_of(&v1()[1]));
    assert_eq!(had.last, print_of(trim));
    assert!(had.served);
}

#[test]
fn a_tool_added_is_recorded_as_first_served_and_not_said() {
    let mut added = v1();
    added.push(tool("cut_clip", "Cuts a clip in two.", &["cut"]));
    let again = reopened(begun(&v1()), &added);
    assert_eq!(again.prompt, format!("{}\n\n{APPS}", own(&added)));
    assert_eq!(again.notes, [] as [Value; 0]);
    let given = again.saved.given.expect("kept");
    let print = print_of(&added[2]);
    assert_eq!(
        given.tools["cut_clip"],
        GivenTool::new(print.clone(), print)
    );
}

#[test]
fn a_tool_removed_is_said_once_to_the_user_and_always_to_the_agent() {
    let fewer = vec![v1()[1].clone()];
    let again = reopened(begun(&v1()), &fewer);
    assert!(
        again.prompt.ends_with(
            "\n\nThese tools are no longer available, so don't call them: \
             mcp__caf__word_count.\n\nHelp with the user's clips."
        ),
        "{}",
        again.prompt
    );
    assert!(again.prompt.contains(CHANGED));
    assert!(!again.prompt.contains("<tool"), "none changed");
    // The app no longer registers it, so it's titled by its name.
    assert_eq!(
        again.notes,
        [json!({ "type": "ToolsChanged", "value": {
            "changed": [], "removed": [{ "name": "word_count", "title": "word_count" }],
        } })]
    );
    let given = again.saved.given.clone().expect("kept");
    assert!(!given.tools["word_count"].served, "kept, not served");

    // Opened again, still without it: the agent is told again, as its
    // session still has it; the user isn't.
    let third = reopened_again(again.saved, &fewer);
    assert_eq!(third.prompt, again.prompt);
    assert_eq!(third.notes, [] as [Value; 0]);
    assert_eq!(third.saved.given, Some(given));
}

#[test]
fn each_change_is_said_once_to_the_user_and_the_agent_has_them_against_its_first() {
    let second = reopened(begun(&v1()), &v2());
    assert_eq!(second.notes, [tools_changed(&["trim_clip"], &[])]);
    let third = reopened_again(second.saved, &v3());
    assert!(third.prompt.contains(&whole(&v3()[1])), "{}", third.prompt);
    assert_eq!(third.notes, [tools_changed(&["trim_clip"], &[])]);
    let given = third.saved.given.clone().expect("kept");
    assert_eq!(given.tools["trim_clip"].first, print_of(&v1()[1]));
    assert_eq!(given.tools["trim_clip"].last, print_of(&v3()[1]));

    // Opened again with no new change: the agent is told again, as its
    // session still has the first; the user isn't.
    let fourth = reopened_again(third.saved, &v3());
    assert_eq!(fourth.prompt, third.prompt);
    assert_eq!(fourth.notes, [] as [Value; 0]);
    assert_eq!(fourth.saved.given, Some(given));
}

#[test]
fn a_tool_changed_back_to_what_the_session_began_with_is_said_to_the_user_only() {
    let second = reopened(begun(&v1()), &v2());
    let back = reopened_again(second.saved, &v1());
    assert_eq!(back.prompt, format!("{}\n\n{APPS}", own(&v1())));
    assert_eq!(back.notes, [tools_changed(&["trim_clip"], &[])]);
}

#[test]
fn a_new_session_starts_the_record_again_and_says_nothing() {
    let saved = begun(&v1());
    let mut script = run_of(&v2());
    let restore = RestoreChat::new(CHAT, Shelf(SHELF.to_owned())).with_tools(tools(&v2()));
    let out = script.restore(restore).1;
    let ticket = with(&out, "storage")[0]["storage"]["value"]["ticket"]
        .as_u64()
        .expect("a ticket");
    let mut kept = saved.clone();
    let out = script.storage(ticket, StorageEvent::Loaded(Box::new(saved)));
    store(&mut script, &mut kept, &out);
    let out = script.send(CHAT, "Go on").1;
    let proc = with(&out, "start")[0]["start"].as_u64().expect("a process");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    let out = script.answers(proc, init, &claude_init());
    let resume = sent(&out, "session/resume");
    assert!(resume["params"]["_meta"].to_string().contains(CHANGED));
    // The agent has lost it: a new session is opened, told nothing.
    let id = resume["id"].as_u64().expect("an id");
    let out = script.fails(
        proc,
        id,
        &json!({ "code": -32002, "message": "Resource not found" }),
    );
    let new = sent(&out, "session/new");
    assert!(
        !(new["params"]["_meta"].to_string()).contains("since this conversation began"),
        "{new}"
    );
    let id = new["id"].as_u64().expect("an id");
    let out = script.answers(
        proc,
        id,
        &json!({ "modes": default_modes(), "sessionId": "sess-2" }),
    );
    store(&mut script, &mut kept, &out);
    assert_eq!(notes(&script), [json!({ "type": "SessionGone" })]);
    script.at(5000);
    let out = script.woken();
    store(&mut script, &mut kept, &out);
    assert_eq!(kept.session.as_ref().map(|s| s.0.as_str()), Some("sess-2"));
    assert_eq!(
        kept.given,
        Some(record(&[CafTool::Read, CafTool::TaskStop], &v2()))
    );
}

#[test]
fn a_session_saved_before_caf_kept_its_tools_is_told_of_every_tool_each_time() {
    let mut old = begun(&v1());
    old.given = None;
    let again = reopened(old, &v1());
    assert!(again.prompt.contains(MAY_HAVE), "{}", again.prompt);
    assert!(again.prompt.contains("may be out of date"));
    let given: Vec<String> = (again.prompt.match_indices("<tool name=\""))
        .map(|(at, _)| {
            again.prompt[at + "<tool name=\"".len()..]
                .split('"')
                .next()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    assert_eq!(
        given,
        [
            "mcp__caf__Read",
            "mcp__caf__TaskStop",
            "mcp__caf__word_count",
            "mcp__caf__trim_clip"
        ]
    );
    assert!(again.prompt.ends_with(&format!("</tool>\n\n{APPS}")));
    // The user isn't told: nothing is known to have changed.
    assert_eq!(again.notes, [] as [Value; 0]);
    let given = again.saved.given.clone().expect("kept from now");
    assert!(given.first_unknown);
    assert_eq!(given.tools["trim_clip"].last, print_of(&v1()[1]));

    // Its session goes on being told of every tool; and now what changes
    // since is known, the user is told of that.
    let third = reopened_again(again.saved, &v2());
    assert!(third.prompt.contains(MAY_HAVE));
    assert_eq!(third.prompt.matches("<tool name=").count(), 4);
    assert_eq!(third.notes, [tools_changed(&["trim_clip"], &[])]);
}

#[test]
fn an_agent_that_doesnt_keep_its_tools_isnt_told() {
    use crate::profiles::{Builtin, ProfileChoice};
    let mut old = begun(&v1());
    old.given = None;
    let mut script = run_of(&v1());
    let restore = RestoreChat::new(CHAT, Shelf(SHELF.to_owned())).with_tools(tools(&v1()));
    let out = script.restore(restore).1;
    let ticket = with(&out, "storage")[0]["storage"]["value"]["ticket"]
        .as_u64()
        .expect("a ticket");
    script.storage(ticket, StorageEvent::Loaded(Box::new(old)));
    let claude = ProfileChoice::Builtin(Builtin::ClaudeAgentAcp);
    assert!(script.core.tools_note_for(CHAT, &claude).is_some());
    let plain = ProfileChoice::Builtin(Builtin::TestPlain);
    assert!(!plain.keeps_tool_definitions());
    assert_eq!(script.core.tools_note_for(CHAT, &plain), None);
}

/// The entries of `writes` adding to the journal what a session was given.
fn given_entries(writes: &[Value]) -> Vec<Value> {
    (writes.iter())
        .filter(|write| write["type"] == "Append")
        .flat_map(|write| {
            write["value"]["entries"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter(|entry| entry["type"] == "Given")
        .collect()
}

#[test]
fn what_the_session_was_given_is_added_to_the_journal_as_it_changes() {
    let again = reopened_as(begun(&v1()), &v2(), tools(&v2()), (false, true));
    // Added to the journal, not only written whole.
    assert!(
        (again.writes.iter()).all(|write| write["type"] == "Append"),
        "{:#?}",
        again.writes
    );
    let given = given_entries(&again.writes);
    assert_eq!(given.len(), 1, "{:#?}", again.writes);
    let trim = &given[0]["value"]["tools"]["trim_clip"];
    assert_eq!(trim["first"], json!(print_of(&v1()[1]).0));
    assert_eq!(trim["last"], json!(print_of(&v2()[1]).0));

    // Nothing changed, nothing of it is added.
    let same = reopened_as(begun(&v1()), &v1(), tools(&v1()), (false, true));
    assert!(
        (same.writes.iter()).any(|write| write["type"] == "Append"),
        "it's written"
    );
    assert_eq!(given_entries(&same.writes), [] as [Value; 0]);
}

#[test]
fn a_tool_served_again_after_it_was_removed_is_said_to_have_changed() {
    let fewer = vec![v1()[1].clone()];
    let gone = reopened(begun(&v1()), &fewer);
    let back = reopened_again(gone.saved, &v1());
    // The session has it as it began: the agent needn't be told.
    assert_eq!(back.prompt, format!("{}\n\n{APPS}", own(&v1())));
    assert_eq!(back.notes, [tools_changed(&["word_count"], &[])]);
    assert!(back.saved.given.expect("kept").tools["word_count"].served);
}

#[test]
fn a_session_opened_again_in_the_same_run_is_told_again_and_the_user_isnt() {
    use crate::event::{AgentEvent, Exit};
    let again = reopened(begun(&v1()), &v2());
    assert_eq!(again.notes, [tools_changed(&["trim_clip"], &[])]);
    let (mut script, proc) = again.run;
    let said = notes(&script).len();
    // Its adapter dies, and the next message starts another.
    script.agent(proc, AgentEvent::Exited(Exit::Code(1)));
    script.agent(proc, AgentEvent::OutputClosed);
    script.agent(proc, AgentEvent::Group { empty: true });
    let out = script.send(CHAT, "And again").1;
    let next = with(&out, "start")[0]["start"].as_u64().expect("a process");
    let init = sent(&out, "initialize")["id"].as_u64().expect("an id");
    let out = script.answers(next, init, &claude_init());
    let resume = sent(&out, "session/resume");
    assert_eq!(
        resume["params"]["_meta"]["claudeCode"]["options"]["systemPrompt"],
        again.prompt.as_str()
    );
    let id = resume["id"].as_u64().expect("an id");
    script.answers(next, id, &json!({ "modes": default_modes() }));
    let notes = notes(&script);
    assert_eq!(notes.len(), said, "no new note: {notes:#?}");
}

#[test]
fn one_of_cafs_own_tools_removed_is_named_by_its_listed_title() {
    let app = v1();
    let without = Tools::none().and_app(app.iter().map(|tool| tool.name.clone()));
    let again = reopened_as(begun(&app), &app, without, (false, false));
    assert!(
        again
            .prompt
            .contains("These tools are no longer available, so don't call them: mcp__caf__Read."),
        "{}",
        again.prompt
    );
    assert_eq!(
        again.notes,
        [json!({ "type": "ToolsChanged", "value": {
            "changed": [], "removed": [{ "name": "Read", "title": "Read file" }],
        } })]
    );
}
