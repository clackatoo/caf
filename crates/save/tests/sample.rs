//! The samples that pin each version of the saved format:
//! `samples/save/v<VERSION>/`, a chat with one of every kind of item, turn
//! and change in it, an app item and data slot included, saved by that
//! version.
//!
//! - `header`, `snapshot` and `journal` are the format's own bytes, as
//!   [`encode_header`], [`encode_snapshot`] and [`encode_record`] wrote
//!   them;
//! - `files/` is the same chat as [`FileStore`] keeps it, with a second
//!   chat, squeezed;
//! - `shapes.ts` and `variants.txt` are every saved type's shape as that
//!   version had it: its fields and variants.
//!
//! Every version's sample must always read as the values below say, so a
//! change to how any of it is read fails. They aren't compared byte for
//! byte, as zstd may compress the same thing differently from one zstd to
//! the next; what's inside them is, for the version this CAF writes, so
//! a change to what's saved fails until [`VERSION`] goes up. The values
//! only write the files, and only under `CAF_BLESS_SAMPLE`, for the
//! version this CAF writes, which is for a version not yet released.
//!
//! The app's types here are part of the samples: they're the app that
//! saved them, so they never change either.

use std::fs;
use std::path::{Path, PathBuf};

use caf_core::directive::StorageDirective;
use caf_core::event::StorageEvent;
use caf_core::save::{Entry, Header, Saved};
use caf_core::{AppData, AppItem, ChatId, ItemKind, NoAppData, NoAppItems, Shelf, Ticket};
use caf_save::{
    FileStore, Squeeze, Store, VERSION, decode, decode_header, encode_header, encode_record,
    encode_snapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What a test failing here means.
const CHANGED: &str = "a sample no longer reads as it did: what reads a released version of the \
    saved format has changed. Saves stay readable forever: a change to what's saved needs a new \
    version (caf_save::VERSION), with a sample of its own, and a migration if it's a change of \
    shape. Only while a version is unreleased may `CAF_BLESS_SAMPLE=1 cargo test -p caf-save \
    --test sample` rewrite its sample";

/// The app's own item, as the app that saved the sample had it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pin {
    place: String,
    zoom: u8,
    #[serde(default)]
    tags: Vec<String>,
}

impl AppItem for Pin {
    fn summary(&self) -> String {
        format!("Moved the map to {}", self.place)
    }
}

/// The app's data, as the app that saved the sample had it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Notes {
    title: String,
    pinned: bool,
    project: Option<PathBuf>,
}

impl AppData for Notes {
    fn label(&self) -> Option<String> {
        Some(self.title.clone())
    }
}

/// Where a version's sample is kept: the one this CAF writes written
/// first under `CAF_BLESS_SAMPLE`, once for every test.
fn folder(version: u32) -> PathBuf {
    static BLESSED: std::sync::Once = std::sync::Once::new();
    let folder = (Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/save"))
        .join(format!("v{version}"));
    if version == VERSION && std::env::var_os("CAF_BLESS_SAMPLE").is_some() {
        BLESSED.call_once(|| bless(&folder));
    }
    folder
}

/// What a version's sample holds, as the values that wrote it.
struct Sample {
    header: Header,
    before: Saved<Pin, Notes>,
    records: Vec<Vec<Entry<Pin, Notes>>>,
    after: Saved<Pin, Notes>,
    squeezed: Saved<Pin, Notes>,
}

/// A version's sample's values.
fn sample(version: u32) -> Sample {
    match version {
        // The same values in each: what's added since is checked by
        // reading, and by the newest sample's shapes.
        1..=10 => Sample {
            header: from(header(version, 9)),
            before: before(),
            records: records(version),
            after: after(version),
            squeezed: squeezed(),
        },
        _ => panic!("samples/save/v{version} has no values here: add them, and bless its sample"),
    }
}

/// The chat's id.
fn id() -> ChatId {
    ChatId::from_number(1)
}

/// The shelf it's on in `files/`.
fn shelf() -> Shelf {
    Shelf("work".into())
}

/// `ms` milliseconds into the sample's time.
fn wall(ms: i64) -> i64 {
    1_800_000_000_000 + ms
}

/// A window from `start` to `end`.
fn ended(start: i64, end: i64) -> Value {
    json!({ "start": wall(start), "end": { "type": "At", "value": wall(end) } })
}

/// An item.
fn item(id: u64, parent: Option<u64>, kind: Value) -> Value {
    json!({ "id": id, "window": ended(id as i64, id as i64 + 1), "parent": parent, "kind": kind })
}

/// A tool call.
fn tool(kind: &str, status: &str, app: Value) -> Value {
    json!({
        "title": format!("{kind} lib.rs"),
        "kind": { "type": kind },
        "status": { "type": status },
        "origin": { "type": "NotRecorded" },
        "action": null,
        "input": { "path": "lib.rs", "lines": [1, 20] },
        "input_cut": null,
        "result": [{ "type": "Text", "value": { "text": "fn main() {}\n", "cut": null } }],
        "locations": [],
        "locations_cut": 0,
        "decision": { "type": "NotRecorded" },
        "app": app,
    })
}

/// A turn.
fn turn(id: u64, starter: Value, life: Value, items: Vec<Value>) -> Value {
    json!({
        "id": id,
        "starter": starter,
        "life": life,
        "window": ended(id as i64 * 100, id as i64 * 100 + 50),
        "items": items,
        "imported": false,
    })
}

/// A message.
fn said(text: &str) -> Value {
    json!({ "parts": [{ "type": "Text", "value": text }] })
}

/// The chat as its snapshot has it.
fn before() -> Saved<Pin, Notes> {
    let kinds = [
        "Read", "Edit", "Delete", "Move", "Search", "Execute", "Think", "Fetch", "Other",
    ];
    let statuses = ["Pending", "Running", "Done", "Failed"];
    let mut work = vec![
        item(
            10,
            None,
            json!({ "type": "Words", "value": "On it: **two** things." }),
        ),
        item(
            11,
            Some(10),
            json!({ "type": "Thinking", "value": "Reading the tests." }),
        ),
    ];
    work.extend((12..).zip(kinds).map(|(id, kind)| {
        let status = statuses[id as usize % statuses.len()];
        item(
            id,
            None,
            json!({ "type": "Tool", "value": tool(kind, status, Value::Null) }),
        )
    }));
    let pinned = json!({ "place": "Odesa", "zoom": 7, "tags": ["coast"] });
    work.extend([
        item(30, None, json!({ "type": "Tool", "value": tool("Other", "Done", pinned) })),
        item(31, None, json!({ "type": "Compacted", "value": {} })),
        item(32, None, json!({ "type": "App", "value": { "place": "Kyiv", "zoom": 9, "tags": [] } })),
        item(
            33,
            None,
            json!({ "type": "Unknown", "value": {
                "what": "plan",
                "raw": { "sessionUpdate": "plan", "entries": [{ "content": "Fix it", "priority": 1 }] },
                "summary": null,
            }}),
        ),
    ]);
    let notes = [
        "SessionGone",
        "CannotContinue",
        "SessionStuck",
        "NotInstalled",
        "InstallFailed",
        "SignedIn",
    ];
    let notes = (40..).zip(notes).map(|(id, note)| {
        item(
            id,
            None,
            json!({ "type": "Note", "value": { "type": note } }),
        )
    });
    let failed = json!({ "type": "Failed", "value": {
        "reason": { "type": "UsageLimit" },
        "agent_said": "Try again at 5pm",
        "remedy": { "type": "SendAgain" },
    }});
    let finished = json!({ "type": "Finished" });
    let turns = vec![
        json!({
            "id": 1,
            "starter": { "type": "User", "value": said("Earlier") },
            "life": finished,
            "window": { "start": null, "end": { "type": "Unknown" } },
            "items": [{
                "id": 2,
                "window": { "start": null, "end": { "type": "Unknown" } },
                "parent": null,
                "kind": { "type": "Words", "value": "From before." },
            }],
            "imported": true,
        }),
        turn(
            3,
            json!({ "type": "User", "value": said("Fix the tests") }),
            finished.clone(),
            work,
        ),
        turn(
            4,
            json!({ "type": "Caf" }),
            finished.clone(),
            notes.collect(),
        ),
        turn(
            5,
            json!({ "type": "Agent" }),
            json!({ "type": "CutOff" }),
            vec![],
        ),
        turn(
            6,
            json!({ "type": "OtherChat", "value": { "from": ChatId::from_number(2), "message": said("Over to you") } }),
            failed,
            vec![],
        ),
        turn(
            7,
            json!({ "type": "Notice", "value": "The map moved" }),
            json!({ "type": "Stopped" }),
            vec![],
        ),
        turn(
            8,
            json!({ "type": "User", "value": said("And the docs") }),
            json!({ "type": "Running" }),
            vec![json!({
                "id": 80,
                "window": { "start": wall(800), "end": { "type": "Open" } },
                "parent": null,
                "kind": { "type": "Words", "value": "Starting" },
            })],
        ),
    ];
    from(json!({
        "header": header(1, 4),
        "chat": {
            "id": id(),
            "agent": "claude",
            "cwd": "/work",
            "state": { "type": "Open", "value": { "session": "s1" } },
            "turns": turns,
            "usage": { "used": 5000, "size": 200_000, "cost": { "amount": 0.25, "currency": "USD" } },
            "questions": [
                {
                    "id": 90,
                    "window": { "start": wall(810), "end": { "type": "Open" } },
                    "kind": { "type": "Permission", "value": {
                        "tool": 17,
                        "title": "Run cargo test",
                        "options": [
                            { "id": "allow", "label": "Allow", "kind": { "type": "AllowOnce" } },
                            { "id": "always", "label": "Always", "kind": { "type": "AllowAlways" } },
                            { "id": "reject", "label": "Reject", "kind": { "type": "RejectOnce" } },
                            { "id": "never", "label": "Never", "kind": { "type": "RejectAlways" } },
                            { "id": "other", "label": "Other", "kind": { "type": "Other" } },
                        ],
                    }},
                },
                {
                    "id": 91,
                    "window": { "start": wall(820), "end": { "type": "Open" } },
                    "kind": { "type": "SlowToOpen", "value": { "adapter_answered": true } },
                },
            ],
        },
        "session": "s1",
        "data": { "title": "Fix the tests", "pinned": true, "project": "/work/caf" },
    }))
}

/// The chat's header, with `turns` turns, as `version` wrote it after
/// its journal: from version 5, archived, as the journal leaves it.
fn header(version: u32, turns: u64) -> Value {
    let mut header = json!({
        "chat": id(),
        "agent": "claude",
        "profile": "claude-agent-acp",
        "cwd": "/work",
        "made": wall(0),
        "changed": wall(2000),
        "label": "Fix the tests",
        "first": "Fix the tests",
        "turns": turns,
        "closed": false,
    });
    if version >= 5 {
        header["closed"] = json!(true);
        header["archived"] = json!(wall(1200));
    }
    header
}

/// What the journal adds, a record at a time: one of every kind of
/// change, and of entry; from version 2, a chat lost as CAF can't turn
/// off its agent's own tools; from version 3, the agent's settings, the
/// model a turn was sent on, the notes about settings, and a message
/// failed as a setting couldn't be applied; from version 4, what a turn
/// spent and what the chat has spent; from version 5, the names of
/// the choices in those notes and of the models a turn spent on, and the
/// chat archived; from version 7, calls cancelled by the user and by
/// the agent, and the note that CAF's tools were lost; and from version
/// 8, a background job and a TaskStop.
fn records(version: u32) -> Vec<Vec<Entry<Pin, Notes>>> {
    let change = |change: Value| json!({ "type": "Change", "value": change });
    let own_tools = change(
        json!({ "type": "State", "value": { "type": "Lost", "value": {
            "reason": { "type": "Incompatible", "value": { "type": "OwnTools" } },
        }}}),
    );
    let mut last = vec![
        json!({ "type": "Data", "value": { "title": "Fix the tests and docs", "pinned": false, "project": null } }),
        json!({ "type": "Session", "value": null }),
    ];
    if version >= 2 {
        last.push(own_tools);
    }
    if version >= 3 {
        last.extend(settings(version).into_iter().map(change));
    }
    if version >= 4 {
        last.extend(spent(version).into_iter().map(change));
    }
    last.push(change(
        json!({ "type": "State", "value": { "type": "Idle" } }),
    ));
    if version >= 5 {
        last.push(change(
            json!({ "type": "State", "value": { "type": "Closed" } }),
        ));
        last.push(change(json!({ "type": "Archived", "value": wall(1200) })));
    }
    let mut first: Vec<Value> = from(json!([
        change(json!({ "type": "Appended", "value": { "item": 80, "text": " on the docs." } })),
        change(
            json!({ "type": "ItemEnded", "value": { "item": 80, "end": { "type": "At", "value": wall(900) } } })
        ),
        change(json!({ "type": "ItemAdded", "value": {
            "turn": 8,
            "item": item(81, None, json!({ "type": "App", "value": { "place": "Lviv", "zoom": 4, "tags": [] } })),
        }})),
        change(
            json!({ "type": "ToolChanged", "value": { "item": 12, "tool": tool("Read", "Done", Value::Null) } })
        ),
        change(
            json!({ "type": "Usage", "value": { "used": 6000, "size": 200_000, "cost": null } })
        ),
        change(json!({ "type": "QuestionGone", "value": 90 })),
        change(json!({ "type": "QuestionAsked", "value": {
            "id": 92,
            "window": { "start": wall(950), "end": { "type": "Open" } },
            "kind": { "type": "Permission", "value": { "tool": null, "title": "Fetch docs.rs", "options": [] } },
        }})),
    ]));
    if version >= 7 {
        first.extend(stopped().into_iter().map(change));
    }
    if version >= 8 {
        first.extend(jobs().into_iter().map(change));
    }
    if version >= 9 {
        first.extend(tools_changed().into_iter().map(change));
    }
    if version >= 10 {
        first.extend(skill_used().into_iter().map(change));
    }
    let mut records = json!([
        first,
        [
            change(json!({ "type": "TurnLife", "value": {
                "turn": 8, "life": { "type": "Finished" }, "end": { "type": "At", "value": wall(1000) },
            }})),
            change(json!({ "type": "TurnAdded", "value": turn(9, json!({ "type": "User", "value": said("Thanks") }), json!({ "type": "Waiting" }), vec![]) })),
            change(json!({ "type": "TurnInserted", "value": {
                "before": 9,
                "turn": turn(10, json!({ "type": "Caf" }), json!({ "type": "Finished" }), vec![
                    item(100, None, json!({ "type": "Note", "value": { "type": "SessionGone" } })),
                ]),
            }})),
            change(json!({ "type": "State", "value": { "type": "Lost", "value": {
                "reason": { "type": "AgentStopped", "value": { "stderr": ["out of memory"] } },
            }}})),
            { "type": "Session", "value": "s2" },
        ],
        last,
    ]);
    if version >= 9 {
        records[1].as_array_mut().expect("a batch").push(given());
    }
    if version >= 10 {
        records[1]
            .as_array_mut()
            .expect("a batch")
            .extend(skill_ran().into_iter().map(change));
    }
    from(records)
}

/// What version 10 added: the model using a skill, and the note that a
/// chat's skills couldn't be read.
fn skill_used() -> Vec<Value> {
    let mut used = tool("Read", "Done", Value::Null);
    used["title"] = json!("Use skill review");
    used["origin"] = json!({ "type": "Caf", "value": { "type": "Skill" } });
    used["action"] = json!({ "type": "UseSkill", "value": { "skill": "review" } });
    used["input"] = json!({ "skill": "review", "args": "src/lib.rs" });
    used["decision"] = json!({ "type": "NotAsked" });
    vec![
        json!({ "type": "ItemAdded", "value": {
            "turn": 8,
            "item": item(84, None, json!({ "type": "Tool", "value": used })),
        }}),
        json!({ "type": "ItemAdded", "value": {
            "turn": 8,
            "item": item(85, None, json!({ "type": "Note", "value": { "type": "SkillsUnread", "value": {
                "why": "reading them took longer than 3 s",
            }}})),
        }}),
    ]
}

/// And a message that ran a skill with `/review`, kept as typed and
/// marked as it loaded; and one with `/deploy`, which failed as the
/// skill had gone, and so ran nothing.
fn skill_ran() -> Vec<Value> {
    let user = |text: &str| json!({ "type": "User", "value": said(text) });
    vec![
        json!({ "type": "TurnAdded", "value": turn(11, user("/review src/lib.rs"), json!({ "type": "Waiting" }), vec![]) }),
        json!({ "type": "TurnSkill", "value": { "turn": 11, "skill": "review" } }),
        json!({ "type": "TurnAdded", "value": turn(15, user("/deploy"), json!({ "type": "Failed", "value": {
            "reason": { "type": "SkillUnavailable", "value": { "skill": "deploy", "why": { "type": "Missing" } } },
            "agent_said": null,
            "remedy": null,
        }}), vec![]) }),
    ]
}

/// What version 9 added: the note that a chat's tools changed since its
/// session began.
fn tools_changed() -> Vec<Value> {
    vec![json!({ "type": "ItemAdded", "value": {
        "turn": 8,
        "item": item(83, None, json!({ "type": "Note", "value": { "type": "ToolsChanged", "value": {
            "changed": [{ "name": "edit_project", "title": "Edit the project" }],
            "removed": [{ "name": "old_render", "title": "Render old style" }],
        }}})),
    }})]
}

/// And what the new session was given of CAF's tools: Bash as first
/// served, `edit_project` changed since, and `old_render` no longer
/// served.
fn given() -> Value {
    let print = |c: char| c.to_string().repeat(64);
    json!({ "type": "Given", "value": { "tools": {
        "Bash": { "first": print('a'), "last": print('a'), "served": true },
        "edit_project": { "first": print('b'), "last": print('c'), "served": true },
        "old_render": { "first": print('d'), "last": print('d'), "served": false },
    }, "first_unknown": false }})
}

/// What version 7 added: a call the user stopped, one the agent did, and
/// the note that CAF's tools stopped working.
fn stopped() -> Vec<Value> {
    let cancelled = |kind: &str, by: &str| {
        let mut call = tool(kind, "Cancelled", Value::Null);
        call["stopped_by"] = json!({ "type": by });
        call
    };
    vec![
        json!({ "type": "ToolChanged", "value": { "item": 13, "tool": cancelled("Edit", "User") } }),
        json!({ "type": "ToolChanged", "value": { "item": 14, "tool": cancelled("Delete", "Agent") } }),
        json!({ "type": "ItemAdded", "value": {
            "turn": 8,
            "item": item(82, None, json!({ "type": "Note", "value": { "type": "ToolsLost" } })),
        }}),
    ]
}

/// What version 8 added: a command run in the background, a job still
/// running, the TaskStop call that stopped another, and that job,
/// cancelled by the agent.
fn jobs() -> Vec<Value> {
    let mut job = tool("Execute", "Running", Value::Null);
    job["origin"] = json!({ "type": "Caf", "value": { "type": "Bash" } });
    job["action"] = json!({ "type": "Run", "value": {
        "command": "cargo test", "folder": "/work", "background": true,
    }});
    job["job"] = json!(2);
    let mut stop = tool("Other", "Done", Value::Null);
    stop["origin"] = json!({ "type": "Caf", "value": { "type": "TaskStop" } });
    stop["action"] = json!({ "type": "Stop", "value": { "job": 1 } });
    stop["decision"] = json!({ "type": "NotAsked" });
    let mut stopped = tool("Execute", "Cancelled", Value::Null);
    stopped["origin"] = json!({ "type": "Caf", "value": { "type": "Bash" } });
    stopped["action"] = json!({ "type": "Run", "value": {
        "command": "sleep 100", "folder": "/work", "background": true,
    }});
    stopped["job"] = json!(1);
    stopped["stopped_by"] = json!({ "type": "Agent" });
    vec![
        json!({ "type": "ToolChanged", "value": { "item": 15, "tool": job } }),
        json!({ "type": "ToolChanged", "value": { "item": 16, "tool": stop } }),
        json!({ "type": "ToolChanged", "value": { "item": 17, "tool": stopped } }),
    ]
}

/// What version 3 added: the chat's settings, the model turn 8 was sent
/// on, CAF's notes about settings, and the message waiting failed as a
/// setting couldn't be applied. The notes name their choices from version
/// 5; an older version's read with no name.
fn settings(version: u32) -> Vec<Value> {
    let choice = |id: &str, name: &str, group: Value| json!({ "id": id, "name": name, "description": null, "group": group });
    let offered = json!([
        {
            "kind": { "type": "Model" },
            "name": "Model",
            "form": { "type": "Choices", "value": [
                { "id": "default", "name": "Default (recommended)", "description": "Opus 4.7", "group": null },
                choice("sonnet", "Sonnet", Value::Null),
                choice("haiku", "Haiku", json!("Older")),
            ] },
            "current": { "type": "Choice", "value": "default" },
        },
        {
            "kind": { "type": "Effort" },
            "name": "Effort",
            "form": { "type": "Choices", "value": [choice("low", "Low", Value::Null), choice("high", "High", Value::Null)] },
            "current": null,
        },
        {
            "kind": { "type": "Fast" },
            "name": "Fast mode",
            "form": { "type": "Switch" },
            "current": { "type": "Switch", "value": false },
        },
    ]);
    let note = |id: u64, note: Value| json!({ "type": "ItemAdded", "value": { "turn": 10, "item": item(id, None, json!({ "type": "Note", "value": note })) } });
    let named = |choice: Value, name: &str| json!({ "choice": choice, "name": (version >= 5).then_some(name) });
    vec![
        json!({ "type": "Settings", "value": {
            "offered": offered,
            "chosen": [
                { "kind": { "type": "Model" }, "value": { "type": "Choice", "value": "sonnet" } },
                { "kind": { "type": "Effort" }, "value": { "type": "Choice", "value": "high" } },
                { "kind": { "type": "Fast" }, "value": { "type": "Switch", "value": true } },
            ],
            "own": [{ "type": "Effort" }, { "type": "Fast" }],
        }}),
        json!({ "type": "TurnModel", "value": { "turn": 8, "model": { "id": "sonnet", "name": "Sonnet 4.6" } } }),
        note(
            101,
            json!({ "type": "AgentChanged", "value": named(json!({ "kind": { "type": "Model" }, "value": { "type": "Choice", "value": "haiku" } }), "Haiku") }),
        ),
        note(
            102,
            json!({ "type": "NotOffered", "value": { "choice": { "kind": { "type": "Fast" }, "value": { "type": "Switch", "value": true } }, "name": null } }),
        ),
        note(
            103,
            json!({ "type": "NotApplied", "value": named(json!({ "kind": { "type": "Effort" }, "value": { "type": "Choice", "value": "high" } }), "High") }),
        ),
        json!({ "type": "TurnLife", "value": {
            "turn": 9,
            "life": { "type": "Failed", "value": {
                "reason": { "type": "SettingNotApplied" }, "agent_said": null, "remedy": { "type": "SendAgain" },
            } },
            "end": { "type": "At", "value": wall(1100) },
        }}),
    ]
}

/// What version 4 added: what turn 8 spent, on two models, with the cost
/// its agent reported, and what the chat has spent. From version 5, the
/// first model is named.
fn spent(version: u32) -> Vec<Value> {
    let tokens = |input: u64, thinking: Value| json!({ "input": input, "cache_read": 3000, "cache_write": 400, "output": 56, "thinking": thinking });
    vec![
        json!({ "type": "TurnSpent", "value": { "turn": 8, "usage": {
            "models": [
                { "model": "claude-sonnet-5-5", "name": (version >= 5).then_some("Sonnet 5.5"), "tokens": tokens(12, json!(7)) },
                { "model": "claude-haiku-5-5", "tokens": tokens(3, Value::Null) },
            ],
            "cost": { "amount": 0.0125, "currency": "USD" },
            "fast": true,
        } } }),
        json!({ "type": "Spend", "value": {
            "tokens": { "input": 15, "cache_read": 6000, "cache_write": 800, "output": 112, "thinking": 7 },
            "reported": 0.0125, "estimated": 0.0, "unpriced": 0, "turns": 1,
        } }),
    ]
}

/// The chat as it reads, its journal of `version`'s sample applied.
fn after(version: u32) -> Saved<Pin, Notes> {
    let mut saved = before();
    for entry in records(version).into_iter().flatten() {
        match entry {
            Entry::Change(change) => saved.chat.apply(&change).expect("it fits"),
            Entry::Session(session) => saved.session = session,
            Entry::Given(given) => saved.given = given,
            Entry::Data(data) => saved.data = data,
            _ => unreachable!(),
        }
    }
    saved
}

/// A value of `T`, from JSON.
fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the sample's JSON is the type's")
}

/// The second chat, in `files/` only, squeezed: the first as it was
/// before its journal, as chat 2.
fn squeezed() -> Saved<Pin, Notes> {
    let mut saved = serde_json::to_value(before()).expect("it's JSON");
    saved["header"]["chat"] = json!(squeezed_id());
    saved["chat"]["id"] = json!(squeezed_id());
    from(saved)
}

/// Its id.
fn squeezed_id() -> ChatId {
    ChatId::from_number(2)
}

/// What a header or snapshot holds, uncompressed.
fn inside(bytes: &[u8]) -> Vec<u8> {
    zstd::stream::decode_all(&bytes[7..]).expect("one frame")
}

/// What each of a journal's records holds, uncompressed.
fn insides(mut journal: &[u8]) -> Vec<Vec<u8>> {
    let mut insides = Vec::new();
    while let Some((length, rest)) = journal.split_first_chunk::<4>() {
        let length = u32::from_le_bytes(*length) as usize;
        insides.push(zstd::stream::decode_all(&rest[..length]).expect("one frame"));
        journal = &rest[length..];
    }
    insides
}

/// The saved types' shapes, as the TypeScript types generated from them
/// say, with nothing but their shapes: every type a saved chat holds,
/// with its fields, and its enums' variants, by name.
fn shapes() -> String {
    let types = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ts/sdk/src/types");
    let mut seen = std::collections::BTreeMap::new();
    let mut waiting = vec![
        "./Saved.ts".to_owned(),
        "./Entry.ts".to_owned(),
        "./Header.ts".to_owned(),
    ];
    while let Some(name) = waiting.pop() {
        if seen.contains_key(&name) {
            continue;
        }
        let text = fs::read_to_string(types.join(&name))
            .unwrap_or_else(|error| panic!("ts/sdk/src/types/{name}: {error}"));
        let mut shape = String::new();
        let mut rest = text.as_str();
        // Doc comments out: they aren't shape.
        while let Some(start) = rest.find("/**") {
            shape.push_str(&rest[..start]);
            let end = rest[start..].find("*/").expect("a comment ends") + start + 2;
            rest = &rest[end..];
        }
        shape.push_str(rest);
        let mut kept = Vec::new();
        for line in shape.lines() {
            let line = line.trim();
            if line.starts_with("import type ") {
                let from = line.split('"').nth(1).expect("where it's from");
                waiting.push(from.to_owned());
            } else if !line.is_empty() && !line.starts_with("//") {
                kept.push(line);
            }
        }
        seen.insert(name, kept.join(" "));
    }
    (seen.values().map(|shape| format!("{shape}\n"))).collect()
}

/// The saved types' fields and variants as serde writes them, with no
/// generated types between: every object in the chats, changes and
/// headers of the newest viewer sample, which caf-core's own tests make
/// hold one of every variant of every enum in them, by where it is, its
/// variant and its fields; and the variants of the two enums that sample
/// can't hold, as serde names them.
fn variants() -> String {
    let viewer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/viewer");
    let newest = (1..)
        .map(|version| viewer.join(format!("v{version}.json")))
        .take_while(|path| path.exists())
        .last()
        .expect("a viewer sample");
    let sample: Value =
        serde_json::from_str(&fs::read_to_string(&newest).expect("it reads")).expect("JSON");
    let mut seen = std::collections::BTreeSet::new();
    for message in sample["to_viewer"].as_array().expect("messages") {
        let value = &message["value"];
        match message["type"].as_str() {
            Some("Picture") => walk(&value["chat"], "chat", &mut seen),
            Some("Changes") => {
                for change in value["changes"].as_array().expect("changes") {
                    walk(&change["change"], "change", &mut seen);
                }
            }
            Some("Saved") => {
                for saved in value.as_array().expect("saved chats") {
                    walk(&saved["header"], "header", &mut seen);
                }
            }
            _ => {}
        }
    }
    /// The variants serde knows of an enum: as it says a tag isn't one.
    fn named<T: serde::de::DeserializeOwned>() -> String {
        let error = serde_json::from_value::<T>(json!({ "type": "?", "value": null }))
            .err()
            .expect("no such variant")
            .to_string();
        let (_, named) = error.split_once("expected one of ").expect("its variants");
        named.to_owned()
    }
    seen.insert(format!(
        "Entry: {}",
        named::<Entry<NoAppItems, NoAppData>>()
    ));
    seen.insert(format!("ItemKind: {}", named::<ItemKind<NoAppItems>>()));
    (seen.into_iter().map(|line| line + "\n")).collect()
}

/// Notes every object in `value`, at `at`: where it is, its variant if
/// it's one, and its fields. What an agent or tool sent, kept as it came,
/// isn't a saved type's shape, so isn't looked inside.
fn walk(value: &Value, at: &str, seen: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            let here = match fields.get("type").and_then(Value::as_str) {
                Some(variant) => format!("{at}<{variant}>"),
                None => at.to_owned(),
            };
            let names: Vec<&str> = fields.keys().map(String::as_str).collect();
            seen.insert(format!("{here} {{{}}}", names.join(", ")));
            for (name, inner) in fields {
                if !["type", "raw", "input"].contains(&name.as_str()) {
                    walk(inner, &format!("{here}.{name}"), seen);
                }
            }
        }
        Value::Array(each) => each
            .iter()
            .for_each(|inner| walk(inner, &format!("{at}[]"), seen)),
        _ => {}
    }
}

/// A folder of the test's own, removed when it's done with.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("caf-save-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Writes the sample of the version this CAF writes.
fn bless(folder: &Path) {
    let values = sample(VERSION);
    let _ = fs::remove_dir_all(folder);
    fs::create_dir_all(folder).expect("the sample's folder");
    let header = encode_header(&values.header);
    let snapshot = encode_snapshot(&values.before, Squeeze::Fast);
    let records: Vec<Vec<u8>> = (values.records.iter())
        .map(|each| encode_record(each))
        .collect();
    fs::write(folder.join("header"), &header).expect("written");
    fs::write(folder.join("snapshot"), &snapshot).expect("written");
    fs::write(folder.join("journal"), records.concat()).expect("written");
    fs::write(folder.join("shapes.ts"), shapes()).expect("written");
    fs::write(folder.join("variants.txt"), variants()).expect("written");
    write_files(&folder.join("files"), &values);
}

/// Keeps a sample's chats in a file store at `files`, as `files/` has
/// them: the first, written whole and then added to, and the second,
/// squeezed.
fn write_files(files: &Path, values: &Sample) {
    let header = encode_header(&values.header);
    let snapshot = encode_snapshot(&values.before, Squeeze::Fast);
    let mut store = FileStore::new(files);
    store
        .snapshot(
            &shelf(),
            id(),
            &encode_header(&values.before.header),
            &snapshot,
        )
        .expect("written");
    for record in &values.records {
        store
            .append(&shelf(), id(), &header, &encode_record(record))
            .expect("written");
    }
    let other = &values.squeezed;
    store
        .snapshot(
            &shelf(),
            squeezed_id(),
            &encode_header(&other.header),
            &encode_snapshot(other, Squeeze::Fast),
        )
        .expect("written");
    store.release(&shelf(), squeezed_id());
    // The first held, so only the second is squeezed.
    FileStore::new(files)
        .squeeze(std::time::Duration::ZERO)
        .expect("squeezed");
    store.release(&shelf(), id());
    for chat in [id(), squeezed_id()] {
        fs::remove_file(files.join(format!("work/{chat}.lock"))).expect("its lock");
    }
    fs::remove_file(files.join("work/.shelf.lock")).expect("its shelf's lock");
}

/// Reads a version's sample's file.
fn read(version: u32, name: &str) -> Vec<u8> {
    fs::read(folder(version).join(name))
        .unwrap_or_else(|error| panic!("samples/save/v{version}/{name}: {error}"))
}

#[test]
fn every_version_reads_as_its_sample_says() {
    for version in 1..=VERSION {
        let values = sample(version);
        let read = |name| read(version, name);
        let changed = format!("v{version}: {CHANGED}");
        assert_eq!(
            decode_header(&read("header")),
            Ok(values.header.clone()),
            "{changed}"
        );
        let saved = decode::<Pin, Notes>(&read("snapshot"), &read("journal"));
        assert_eq!(saved, Ok(values.after.clone()), "{changed}");

        // As the file store keeps it, read from a copy, as loading locks it.
        let copy = Scratch::new(&format!("sample-v{version}"));
        fs::create_dir_all(copy.0.join("work")).expect("a copy");
        let kept = folder(version).join("files/work");
        for entry in fs::read_dir(&kept).expect("the sample's files") {
            let entry = entry.expect("a file");
            fs::copy(entry.path(), copy.0.join("work").join(entry.file_name())).expect("copied");
        }
        let mut store = FileStore::new(&copy.0);
        let mut listed = store.list(&shelf()).expect("it lists");
        listed.sort();
        let stored = store.load(&shelf(), id()).expect("it loads");
        let other = store.load(&shelf(), squeezed_id()).expect("it loads");
        let flags =
            fs::read(copy.0.join(format!("work/{}.caf", squeezed_id()))).expect("it's there")[8];
        assert_eq!(listed.len(), 2, "{changed}");
        assert_eq!(decode_header(&listed[0].1), Ok(values.header), "{changed}");
        let read = decode(&stored.snapshot, &stored.journal);
        assert_eq!(read, Ok(values.after), "{changed}");
        assert_eq!(flags, 1, "{changed}: the second chat is squeezed");
        let read = decode(&other.snapshot, &other.journal);
        assert_eq!(read, Ok(values.squeezed), "{changed}");
    }
}

#[test]
fn a_save_before_version_9_doesnt_know_what_its_session_was_given() {
    for version in 1..=VERSION {
        let read = |name| read(version, name);
        let saved = decode::<Pin, Notes>(&read("snapshot"), &read("journal")).expect("it reads");
        if version < 9 {
            assert_eq!(saved.given, None, "v{version}");
        } else {
            let given = saved.given.expect("known");
            assert!(given.tools["edit_project"].served && !given.tools["old_render"].served);
            assert_ne!(
                given.tools["edit_project"].first,
                given.tools["edit_project"].last
            );
        }
    }
}

/// What a test failing here means.
const SHAPE_CHANGED: &str = "what's saved has changed, but caf_save::VERSION hasn't: every change \
    to a saved type, a field or variant added included, needs a new version, so an older CAF knows \
    it can't read it, with a sample of its own (samples/save/v<VERSION>/). Only while a version is \
    unreleased may `CAF_BLESS_SAMPLE=1 cargo test -p caf-save --test sample` rewrite its sample";

#[test]
fn this_version_writes_what_its_sample_holds() {
    let read = |name| read(VERSION, name);
    let pinned = |name| String::from_utf8(read(name)).expect("text");
    // Every saved type, every field and variant: as the TypeScript types
    // generated from them say, and as serde itself writes them.
    assert!(
        pinned("shapes.ts") == shapes(),
        "shapes.ts: {SHAPE_CHANGED}"
    );
    assert!(
        pinned("variants.txt") == variants(),
        "variants.txt: {SHAPE_CHANGED}"
    );
    // What it writes of the sample's values is what's in the sample.
    let values = sample(VERSION);
    let header = encode_header(&values.header);
    assert!(
        inside(&header) == inside(&read("header")),
        "header: {SHAPE_CHANGED}"
    );
    let snapshot = encode_snapshot(&values.before, Squeeze::Fast);
    assert!(
        inside(&snapshot) == inside(&read("snapshot")),
        "snapshot: {SHAPE_CHANGED}"
    );
    let records: Vec<u8> = (values.records.iter())
        .flat_map(|each| encode_record(each))
        .collect();
    assert!(
        insides(&records) == insides(&read("journal")),
        "journal: {SHAPE_CHANGED}"
    );
}

#[test]
fn this_version_keeps_files_as_its_sample_has_them() {
    let fresh = Scratch::new("sample-layout");
    write_files(&fresh.0, &sample(VERSION));
    let kept = folder(VERSION).join("files/work");
    let names = |folder: &Path| {
        let mut names: Vec<_> = (fs::read_dir(folder).expect("a shelf"))
            .map(|entry| entry.expect("a file").file_name())
            .collect();
        names.sort();
        names
    };
    let fresh = fresh.0.join("work");
    assert_eq!(names(&fresh), names(&kept), "{SHAPE_CHANGED}");
    for name in names(&kept) {
        let name = name.to_str().expect("text").to_owned();
        let (made, pinned) = (
            fs::read(fresh.join(&name)).expect("made"),
            fs::read(kept.join(&name)).expect("pinned"),
        );
        // The store's own prefix byte for byte, what's compressed by what
        // it holds.
        let same = if name.ends_with(".caf") {
            made[..9] == pinned[..9] && inside(&made[9..]) == inside(&pinned[9..])
        } else if name.ends_with(".journal") {
            made[..8] == pinned[..8] && insides(&made[8..]) == insides(&pinned[8..])
        } else {
            inside(&made) == inside(&pinned)
        };
        assert!(same, "{name}: {SHAPE_CHANGED}");
    }
}

/// A copy of version `version`'s sample's `files/`, in a scratch folder
/// of its own.
fn copy_files(version: u32, name: &str) -> Scratch {
    let copy = Scratch::new(name);
    fs::create_dir_all(copy.0.join("work")).expect("a copy");
    let kept = folder(version).join("files/work");
    for entry in fs::read_dir(&kept).expect("the sample's files") {
        let entry = entry.expect("a file");
        fs::copy(entry.path(), copy.0.join("work").join(entry.file_name())).expect("copied");
    }
    copy
}

/// The version a header or snapshot is in.
fn version_of(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[3..7].try_into().expect("a version"))
}

/// Loads the sample's first chat with `carry_out`, as the storage driver
/// does.
fn carry_load(store: &mut dyn Store) -> Option<(Ticket, StorageEvent<Pin, Notes>)> {
    let load = StorageDirective::Load {
        ticket: Ticket(1),
        shelf: shelf(),
        chat: id(),
    };
    caf_save::carry_out(store, load)
}

#[test]
fn an_older_versions_save_is_written_in_this_one_as_its_loaded() {
    for version in 1..VERSION {
        let copy = copy_files(version, &format!("upgrade-v{version}"));
        let values = sample(version);
        let mut store = FileStore::new(&copy.0);
        // Loaded as it was saved.
        match carry_load(&mut store) {
            Some((Ticket(1), StorageEvent::Loaded(saved))) => {
                assert_eq!(*saved, values.after, "v{version}");
            }
            other => panic!("v{version}: loaded, not {other:?}"),
        }
        // Its files are now this version's: its journal folded into its
        // snapshot, under its newest header.
        let mut upgraded = values.after.clone();
        upgraded.header = values.header.clone();
        let listed = store.list(&shelf()).expect("it lists");
        let (_, header) = (listed.iter())
            .find(|(chat, _)| *chat == id())
            .expect("listed");
        assert_eq!(version_of(header), VERSION);
        assert_eq!(decode_header(header), Ok(values.header.clone()));
        store.release(&shelf(), id());
        let stored = FileStore::new(&copy.0)
            .load(&shelf(), id())
            .expect("it loads");
        assert_eq!(version_of(&stored.snapshot), VERSION);
        assert!(
            stored.journal.is_empty(),
            "v{version}: its journal is folded in"
        );
        assert_eq!(
            decode(&stored.snapshot, &stored.journal),
            Ok(upgraded.clone())
        );

        // So adding to it works at once, with no failed write.
        let mut store = FileStore::new(&copy.0);
        assert!(matches!(
            carry_load(&mut store),
            Some((_, StorageEvent::Loaded(_)))
        ));
        let entries: Vec<Entry<Pin, Notes>> = from(json!([{ "type": "Session", "value": "s3" }]));
        let append = StorageDirective::Append {
            ticket: Ticket(2),
            shelf: shelf(),
            header: values.header.clone(),
            entries,
        };
        match caf_save::carry_out(&mut store, append) {
            Some((Ticket(2), StorageEvent::Done { written })) => assert!(written > 0),
            other => panic!("v{version}: added to, not {other:?}"),
        }
        store.release(&shelf(), id());
        let stored = FileStore::new(&copy.0)
            .load(&shelf(), id())
            .expect("it loads");
        upgraded.session = Some(caf_core::ids::AgentSessionId("s3".to_owned()));
        assert_eq!(decode(&stored.snapshot, &stored.journal), Ok(upgraded));
    }
}

/// A file store that may fail to list a shelf, or to write a snapshot, as
/// on a disk that's failing or full.
struct Broken {
    store: FileStore,
    lists: bool,
    snapshots: bool,
}

impl Broken {
    fn new(folder: &Path, lists: bool, snapshots: bool) -> Self {
        Self {
            store: FileStore::new(folder),
            lists,
            snapshots,
        }
    }
}

/// What a broken store says.
fn broken() -> caf_save::StoreError {
    caf_save::StoreError::Io(std::io::Error::other("the disk is failing"))
}

impl Store for Broken {
    fn list(&mut self, shelf: &Shelf) -> Result<Vec<(ChatId, Vec<u8>)>, caf_save::StoreError> {
        if !self.lists {
            return Err(broken());
        }
        self.store.list(shelf)
    }

    fn load(
        &mut self,
        shelf: &Shelf,
        chat: ChatId,
    ) -> Result<caf_save::Stored, caf_save::StoreError> {
        self.store.load(shelf, chat)
    }

    fn snapshot(
        &mut self,
        shelf: &Shelf,
        chat: ChatId,
        header: &[u8],
        snapshot: &[u8],
    ) -> Result<(), caf_save::StoreError> {
        if !self.snapshots {
            return Err(broken());
        }
        self.store.snapshot(shelf, chat, header, snapshot)
    }

    fn append(
        &mut self,
        shelf: &Shelf,
        chat: ChatId,
        header: &[u8],
        record: &[u8],
    ) -> Result<(), caf_save::StoreError> {
        self.store.append(shelf, chat, header, record)
    }

    fn release(&mut self, shelf: &Shelf, chat: ChatId) {
        self.store.release(shelf, chat);
    }

    fn holds(&self, shelf: &Shelf, chat: ChatId) -> bool {
        self.store.holds(shelf, chat)
    }

    fn delete(&mut self, shelf: &Shelf, chat: ChatId) -> Result<(), caf_save::StoreError> {
        self.store.delete(shelf, chat)
    }

    fn move_shelf(&mut self, from: &Shelf, to: &Shelf) -> Result<(), caf_save::StoreError> {
        self.store.move_shelf(from, to)
    }
}

/// The files in `folder` but its locks, by name, with what they hold.
fn files_in(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = (fs::read_dir(folder).expect("files"))
        .map(|entry| entry.expect("a file").path())
        .filter(|path| path.extension().is_none_or(|extension| extension != "lock"))
        .map(|path| {
            let name = path
                .file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned();
            (name, fs::read(&path).expect("read"))
        })
        .collect();
    files.sort();
    files
}

#[test]
fn an_older_versions_save_that_cant_be_written_again_still_loads_as_it_was() {
    // A store that can't write it, can't list its header, or lists one it
    // can't read: nothing is written, so a stale header never goes over a
    // newer one.
    for (case, lists, snapshots, garbled) in [
        ("full", true, false, false),
        ("unlisted", false, true, false),
        ("garbled", true, true, true),
    ] {
        for version in 1..VERSION {
            let copy = copy_files(version, &format!("upgrade-{case}-v{version}"));
            let work = copy.0.join("work");
            if garbled {
                fs::write(work.join(format!("{}.head", id())), b"CAF garbled").expect("written");
            }
            let before = files_in(&work);
            let mut store = Broken::new(&copy.0, lists, snapshots);
            match carry_load(&mut store) {
                Some((_, StorageEvent::Loaded(saved))) => {
                    assert_eq!(*saved, sample(version).after, "{case} v{version}");
                }
                other => panic!("{case} v{version}: loaded, not {other:?}"),
            }
            store.release(&shelf(), id());
            assert_eq!(
                files_in(&work),
                before,
                "{case} v{version}: its save is left as it was"
            );
        }
    }
}

#[test]
fn an_older_save_holding_another_chat_is_never_written_again() {
    for version in 1..VERSION {
        let copy = copy_files(version, &format!("upgrade-other-v{version}"));
        let work = copy.0.join("work");
        // Chat 1's files, kept as chat 3's too.
        let other = ChatId::from_number(3);
        for kind in ["caf", "head", "journal"] {
            fs::copy(
                work.join(format!("{}.{kind}", id())),
                work.join(format!("{other}.{kind}")),
            )
            .expect("copied");
        }
        let before = files_in(&work);
        let mut store = FileStore::new(&copy.0);
        let load = StorageDirective::Load {
            ticket: Ticket(1),
            shelf: shelf(),
            chat: other,
        };
        let loaded = caf_save::carry_out::<Pin, Notes>(&mut store, load);
        assert!(
            matches!(&loaded, Some((_, StorageEvent::Loaded(saved))) if saved.chat.id == id()),
            "v{version}: read as it is, for the core to refuse: {loaded:?}"
        );
        assert!(
            !store.holds(&shelf(), id()),
            "v{version}: chat 1 isn't taken"
        );
        assert!(
            !work.join(format!("{}.lock", id())).exists(),
            "v{version}: nor locked"
        );
        store.release(&shelf(), other);
        assert_eq!(files_in(&work), before, "v{version}: both are as they were");
    }
}

#[test]
fn an_older_save_that_couldnt_be_written_again_is_written_whole_at_its_first_write() {
    for version in 1..VERSION {
        let copy = copy_files(version, &format!("upgrade-later-v{version}"));
        let values = sample(version);
        // Its rewrite fails as it's loaded…
        let mut store = Broken::new(&copy.0, true, false);
        assert!(matches!(
            carry_load(&mut store),
            Some((_, StorageEvent::Loaded(_)))
        ));
        store.snapshots = true;
        // …so the core's first append is refused, as its snapshot is older…
        let entries: Vec<Entry<Pin, Notes>> = from(json!([{ "type": "Session", "value": "s3" }]));
        let append = StorageDirective::Append {
            ticket: Ticket(2),
            shelf: shelf(),
            header: values.header.clone(),
            entries,
        };
        match caf_save::carry_out(&mut store, append) {
            Some((Ticket(2), StorageEvent::Failed(why))) => {
                assert!(why.contains(&format!("of version {version}")), "{why}");
                assert!(!why.contains("damaged"), "{why}");
            }
            other => panic!("v{version}: refused, not {other:?}"),
        }
        // …and it's written whole, as the core does after a failed write.
        let mut whole = values.after.clone();
        whole.header = values.header.clone();
        whole.session = Some(caf_core::ids::AgentSessionId("s3".to_owned()));
        let snapshot = StorageDirective::Snapshot {
            ticket: Ticket(3),
            shelf: shelf(),
            saved: Box::new(whole.clone()),
        };
        assert!(matches!(
            caf_save::carry_out(&mut store, snapshot),
            Some((Ticket(3), StorageEvent::Done { .. }))
        ));
        store.release(&shelf(), id());
        let stored = FileStore::new(&copy.0)
            .load(&shelf(), id())
            .expect("it loads");
        assert_eq!(version_of(&stored.snapshot), VERSION);
        assert!(stored.journal.is_empty(), "v{version}: its journal is new");
        assert_eq!(decode(&stored.snapshot, &stored.journal), Ok(whole));
    }
}
