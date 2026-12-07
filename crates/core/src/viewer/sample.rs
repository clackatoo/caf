//! The sample that pins version 1 of the viewer wire:
//! `samples/viewer/v1.json`, one of every message each way, and of every
//! variant of every enum inside them.
//!
//! The file is what's pinned, not the values below. The test reads it,
//! writes it back out, and must get the same bytes, so a change to how
//! any of it is written fails. The values below only write the file, and
//! only under `CAF_BLESS_SAMPLE=1`, which is for a version not yet
//! released. `CAF_BLESS`, which regenerates the fixtures, never touches
//! it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent::{
    AgentStatus, CannotInstall, InstallFailure, InstallState, SignInLink, SignInState,
};
use crate::change::{Change, Numbered};
use crate::chat::{
    Chat, ChatState, Compacted, Cost, Failure, FailureReason, Incompatible, Item, ItemKind, Lost,
    Note, Part, Remedy, Starter, ToolCall, ToolKind, ToolStatus, Turn, TurnLife, Unknown, Usage,
    UserMessage,
};
use crate::core::{Refused, SessionChoice};
use crate::event::Exit;
use crate::ids::{
    AgentName, AgentSessionId, ChangeNo, ChatId, ItemId, JobId, QuestionId, Shelf, TurnId,
};
use crate::install::SignedInAs;
use crate::kinds::Seen;
use crate::question::{
    Answer, OptionId, OptionKind, Permission, PermissionOption, Question, QuestionKind, SlowChoice,
    SlowToOpen,
};
use crate::save::{CannotRestore, Header, SavedChat, SavedState};
use crate::settings::{KnownSettings, LearnFailure, ModelUsed, SettingChoice};
use crate::shape::{account_limits, model_price, settings, spend, turn_usage};
use crate::skill::{SkillChoice, SkillInfo, SkillProblem, SkillSource};
use crate::time::{End, Wall, Window};
use crate::tool::{
    Action, CafTool, Cut, DecidedBy, Decision, Diff, DiffLine, Ending, Hunk, Image, LineChange,
    Lines, Link, Location, Origin, Output, Piece, StoppedBy, Text, Tools,
};
use crate::usage::{BadQuery, ModelPrice, PriceLayer, PricedModel, UsageQuery};
use crate::viewer::{
    AgentAction, ChatSummary, FromViewer, OpenRequest, Outcome, RequestNo, Rights, ToViewer,
};

/// What the sample holds.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    version: u32,
    from_viewer: Vec<FromViewer>,
    to_viewer: Vec<ToViewer>,
}

/// Where it's kept.
fn path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/viewer/v1.json")
}

/// `sample`, as it's kept.
fn text(sample: &Sample) -> String {
    serde_json::to_string_pretty(sample).expect("it writes as JSON") + "\n"
}

/// `ms` milliseconds into the sample's time.
fn wall(ms: i64) -> Wall {
    Wall(1_800_000_000_000 + ms)
}

/// Something that started at `ms` and is still going.
fn open(ms: i64) -> Window {
    Window {
        start: Some(wall(ms)),
        end: End::Open,
    }
}

/// Something that started at `start` and ended at `end`.
fn ended(start: i64, end: i64) -> Window {
    Window {
        start: Some(wall(start)),
        end: End::At(wall(end)),
    }
}

/// An item with no parent.
fn item(id: u64, window: Window, kind: ItemKind) -> Item {
    Item {
        id: ItemId(id),
        window,
        parent: None,
        kind,
    }
}

/// A turn of CAF's own, not imported.
fn turn(id: u64, starter: Starter, life: TurnLife, window: Window, items: Vec<Item>) -> Turn {
    Turn {
        id: TurnId(id),
        starter,
        life,
        window,
        items,
        imported: false,
        model: None,
        spent: None,
    }
}

/// A tool call, `kind`, as `status`: each kind with a different origin,
/// action, decision and result, so the sample holds one of each.
fn tool(kind: ToolKind, status: ToolStatus) -> ToolCall {
    let path = "/home/user/project/lib.rs".to_owned();
    let caf = |tool| Origin::Caf(tool);
    let other = |name: &str| Action::Tool { name: name.into() };
    let output = |ending| {
        Piece::Output(Output {
            lines: vec!["\u{1b}[32mok\u{1b}[0m".into(), "done".into()],
            dropped: 3,
            ending,
        })
    };
    let (origin, action, decision, result) = match kind {
        ToolKind::Read => (
            caf(CafTool::Read),
            Action::Read {
                path: path.clone(),
                lines: Some(Lines {
                    first: 1,
                    last: Some(40),
                }),
            },
            Decision::Allowed(DecidedBy::Policy {
                reason: Some("reads are allowed".into()),
            }),
            vec![Piece::Text(Text {
                text: "fn main() {}".into(),
                cut: Some(Cut {
                    kept: 12,
                    total: 90_000,
                }),
            })],
        ),
        ToolKind::Edit => (
            caf(CafTool::Edit),
            Action::Edit { path: path.clone() },
            Decision::Allowed(DecidedBy::User {
                option: "Allow".into(),
            }),
            vec![Piece::Diff(Diff {
                path: path.clone(),
                new_file: false,
                added: 1,
                removed: 1,
                hunks: vec![Hunk {
                    lines: vec![
                        DiffLine {
                            change: LineChange::Kept,
                            old: Some(1),
                            new: Some(1),
                            text: "fn main() {".into(),
                        },
                        DiffLine {
                            change: LineChange::Removed,
                            old: Some(2),
                            new: None,
                            text: "    old();".into(),
                        },
                        DiffLine {
                            change: LineChange::Added,
                            old: None,
                            new: Some(2),
                            text: "    new();".into(),
                        },
                    ],
                }],
                more: 2,
            })],
        ),
        ToolKind::Delete => (
            caf(CafTool::Write),
            Action::Write { path: path.clone() },
            Decision::Refused(DecidedBy::Policy { reason: None }),
            vec![Piece::Diff(Diff {
                path: path.clone(),
                new_file: true,
                added: 1,
                removed: 0,
                hunks: Vec::new(),
                more: 1,
            })],
        ),
        ToolKind::Move => (
            Origin::Server {
                server: "files".into(),
                tool: "move".into(),
            },
            other("move"),
            Decision::NotAsked,
            vec![Piece::Link(Link {
                uri: "file:///home/user/project/lib.rs".into(),
                name: "lib.rs".into(),
            })],
        ),
        ToolKind::Search => (
            Origin::Agent("Grep".into()),
            other("Grep"),
            Decision::Undecided,
            vec![Piece::Image(Image {
                mime: "image/png".into(),
                data: Some("iVBORw0KGgo=".into()),
                size: 8,
            })],
        ),
        ToolKind::Execute => (
            caf(CafTool::Bash),
            Action::Run {
                command: "cargo test".into(),
                folder: "/home/user/project".into(),
                background: false,
            },
            Decision::Allowed(DecidedBy::User {
                option: "Allow".into(),
            }),
            vec![output(Some(Ending::Exited(Exit::Code(0))))],
        ),
        ToolKind::Think => (
            Origin::App("note".into()),
            other("note"),
            Decision::NotRecorded,
            vec![Piece::Image(Image {
                mime: "image/jpeg".into(),
                data: None,
                size: 9_000_000,
            })],
        ),
        ToolKind::Fetch => (
            Origin::NotRecorded,
            other("Fetch"),
            Decision::Refused(DecidedBy::User {
                option: "Refuse".into(),
            }),
            vec![
                output(Some(Ending::Unknown)),
                output(Some(Ending::Exited(Exit::Signal(9)))),
            ],
        ),
        ToolKind::Other => (
            caf(CafTool::TaskStop),
            Action::Stop { job: JobId(1) },
            Decision::NotRecorded,
            vec![
                output(None),
                Piece::Unknown(Unknown {
                    what: "hologram".into(),
                    raw: json!({ "type": "hologram" }),
                    summary: None,
                    cut: None,
                }),
            ],
        ),
    };
    ToolCall {
        title: format!("{kind:?} lib.rs"),
        kind,
        status,
        origin,
        action: Some(action),
        input: Some(json!({ "path": "lib.rs" })),
        input_cut: (kind == ToolKind::Read).then_some(Cut {
            kept: 20,
            total: 70_000,
        }),
        result,
        locations: vec![Location {
            path,
            line: (kind == ToolKind::Read).then_some(1),
        }],
        locations_cut: u64::from(kind == ToolKind::Search),
        decision,
        app: None,
        stopped_by: (status == ToolStatus::Cancelled).then_some(StoppedBy::User),
        job: (kind == ToolKind::Execute).then_some(JobId(1)),
    }
}

/// The chat whole: every starter, item, tool and note, and both kinds
/// of question.
fn chat() -> Chat {
    let kinds = [
        ToolKind::Read,
        ToolKind::Edit,
        ToolKind::Delete,
        ToolKind::Move,
        ToolKind::Search,
        ToolKind::Execute,
        ToolKind::Think,
        ToolKind::Fetch,
        ToolKind::Other,
    ];
    let statuses = [
        ToolStatus::Pending,
        ToolStatus::Asking,
        ToolStatus::Running,
        ToolStatus::Done,
        ToolStatus::Failed,
        ToolStatus::Refused,
        ToolStatus::Cancelled,
    ];
    let tools = (kinds.into_iter().zip(statuses.into_iter().cycle()).zip(6..)).map(
        |((kind, status), id)| {
            item(
                id,
                ended(110, 120),
                ItemKind::Tool(Box::new(tool(kind, status))),
            )
        },
    );
    let mut thinking = item(
        5,
        ended(105, 106),
        ItemKind::Thinking("Reading the tests.".into()),
    );
    thinking.parent = Some(ItemId(4));
    let mut items = vec![
        item(4, ended(100, 104), ItemKind::Words("On it.".into())),
        thinking,
    ];
    items.extend(tools);
    // The model using a skill: 15 to 48 are taken.
    let mut skill = tool(ToolKind::Read, ToolStatus::Done);
    skill.title = "Use skill review".into();
    skill.origin = Origin::Caf(CafTool::Skill);
    skill.action = Some(Action::UseSkill {
        skill: "review".into(),
    });
    skill.input = Some(json!({ "skill": "review", "args": "src/lib.rs" }));
    skill.input_cut = None;
    skill.result = vec![Piece::Text(Text {
        text: "Base directory for this skill: /work/.agents/skills/review\n\nReview the code."
            .into(),
        cut: None,
    })];
    items.push(item(50, ended(125, 126), ItemKind::Tool(Box::new(skill))));
    items.push(item(15, ended(130, 130), ItemKind::Compacted(Compacted {})));
    items.push(item(
        16,
        ended(140, 140),
        ItemKind::Unknown(Unknown {
            what: "an update of a kind CAF doesn't know".into(),
            raw: json!({ "sessionUpdate": "plan", "entries": [] }),
            summary: None,
            cut: None,
        }),
    ));
    let notes = [
        Note::SessionGone,
        Note::CannotContinue,
        Note::SessionStuck,
        Note::NotInstalled,
        Note::InstallFailed,
        Note::SignedIn,
        Note::AgentChanged {
            choice: SettingChoice::model("sonnet"),
            name: Some("Sonnet".into()),
        },
        Note::NotOffered {
            choice: SettingChoice::fast(true),
            name: None,
        },
        Note::NotApplied {
            choice: SettingChoice::effort("high"),
            name: Some("High".into()),
        },
        Note::ToolsLost,
        Note::ToolsChanged {
            changed: vec![crate::tool::ToolNamed::new("trim_clip", "Trim a clip")],
            removed: vec![crate::tool::ToolNamed::new(
                "old_render",
                "Render old style",
            )],
        },
        Note::SkillsUnread {
            why: "reading them took longer than 3 s".into(),
        },
    ];
    // 24 to 34 are taken, so the newer notes follow.
    let notes = (notes
        .into_iter()
        .zip([21, 22, 23, 41, 42, 43, 44, 45, 46, 47, 48, 49]))
    .map(|(note, id)| item(id, ended(300, 300), ItemKind::Note(note)))
    .collect();
    let mut imported = turn(
        2,
        Starter::User(UserMessage::text("Earlier")),
        TurnLife::Finished,
        Window::unknown(),
        vec![item(
            3,
            Window::unknown(),
            ItemKind::Words("From before.".into()),
        )],
    );
    imported.imported = true;
    let mut chat = Chat {
        id: ChatId::from_number(1),
        agent: AgentName("claude".into()),
        cwd: "/work".into(),
        state: ChatState::Open {
            session: AgentSessionId("s1".into()),
        },
        turns: vec![
            imported,
            turn(
                17,
                Starter::User(UserMessage::text("Fix the tests")),
                TurnLife::Finished,
                ended(100, 200),
                items,
            ),
            turn(18, Starter::Caf, TurnLife::Finished, ended(300, 300), notes),
            turn(
                19,
                Starter::Agent,
                TurnLife::Running,
                open(400),
                vec![item(20, open(400), ItemKind::Words("Also,".into()))],
            ),
            turn(
                24,
                Starter::OtherChat {
                    from: ChatId::from_number(9),
                    message: UserMessage::text("Review this"),
                },
                TurnLife::Waiting,
                open(500),
                Vec::new(),
            ),
            turn(
                25,
                Starter::Notice("The build failed".into()),
                TurnLife::Waiting,
                open(600),
                Vec::new(),
            ),
        ],
        usage: Some(Usage {
            used: 5000,
            size: 200_000,
            cost: Some(Cost {
                amount: 0.25,
                currency: "USD".into(),
            }),
        }),
        questions: vec![
            Question {
                id: QuestionId(26),
                window: open(410),
                kind: QuestionKind::Permission(Permission {
                    tool: Some(ItemId(11)),
                    title: "Run cargo test".into(),
                    options: [
                        ("allow", OptionKind::AllowOnce),
                        ("allow-always", OptionKind::AllowAlways),
                        ("reject", OptionKind::RejectOnce),
                        ("reject-always", OptionKind::RejectAlways),
                        ("other", OptionKind::Other),
                    ]
                    .into_iter()
                    .map(|(id, kind)| PermissionOption {
                        id: OptionId(id.into()),
                        label: id.into(),
                        kind,
                    })
                    .collect(),
                }),
            },
            Question {
                id: QuestionId(27),
                window: open(420),
                kind: QuestionKind::SlowToOpen(SlowToOpen {
                    adapter_answered: true,
                }),
            },
        ],
        settings: settings(),
        spend: Box::new(spend()),
        archived: None,
    };
    if let Some(finished) = chat.turns.iter_mut().find(|turn| turn.id == TurnId(19)) {
        finished.spent = Some(Box::new(turn_usage()));
    }
    chat
}

/// One of every change, and of every state, life and failure in them.
/// Not a story: they needn't apply in order.
fn changes() -> Vec<Change> {
    let lost = [
        Lost::CouldNotStart {
            error: "No such file or directory".into(),
        },
        Lost::AgentStopped {
            stderr: vec!["out of memory".into()],
        },
        Lost::Restarted,
        Lost::SignInNeeded,
        Lost::Refused {
            message: "Session not found".into(),
        },
        Lost::Stopped,
        Lost::Incompatible(Incompatible::Protocol { version: Some(2) }),
        Lost::Incompatible(Incompatible::Protocol { version: None }),
        Lost::Incompatible(Incompatible::HttpMcp),
        Lost::Incompatible(Incompatible::BadAnswer),
        Lost::Incompatible(Incompatible::OwnTools),
        Lost::InUse,
        Lost::ShutDown,
    ];
    let mut states = vec![
        ChatState::Opening,
        ChatState::Open {
            session: AgentSessionId("s2".into()),
        },
    ];
    states.extend(lost.into_iter().map(|reason| ChatState::Lost { reason }));
    states.push(ChatState::Closed);
    states.push(ChatState::WaitingForAgent);
    states.push(ChatState::Idle);
    let reasons = [
        FailureReason::TooLong,
        FailureReason::TooManySteps,
        FailureReason::Refused,
        FailureReason::SignInNeeded,
        FailureReason::AccessDenied,
        FailureReason::BadRequest,
        FailureReason::UsageLimit,
        FailureReason::ProviderError,
        FailureReason::AgentStopped,
        FailureReason::DidNotStop,
        FailureReason::BadAnswer,
        FailureReason::SettingNotApplied,
        FailureReason::Other,
        FailureReason::SkillUnavailable {
            skill: "review".into(),
            why: SkillProblem::Missing,
        },
        FailureReason::SkillUnavailable {
            skill: "review".into(),
            why: SkillProblem::TooSlow { ms: 3000 },
        },
    ];
    let remedies = [
        Some(Remedy::SendAgain),
        Some(Remedy::SignIn),
        Some(Remedy::NewChat),
        None,
    ];
    let failures = (reasons
        .into_iter()
        .zip(remedies.into_iter().cycle())
        .enumerate())
    .map(|(at, (reason, remedy))| {
        TurnLife::Failed(Failure {
            reason,
            agent_said: (at % 2 == 0).then(|| "Try again at 5pm".into()),
            remedy,
        })
    });
    let ending = |life: TurnLife| Change::TurnLife {
        turn: TurnId(19),
        life,
        end: End::At(wall(900)),
    };
    let mut changes: Vec<Change> = states.into_iter().map(Change::State).collect();
    changes.push(Change::Settings(settings()));
    changes.push(Change::Archived(Some(Wall(1_700_000_120_000))));
    changes.push(Change::Archived(None));
    changes.push(Change::TurnAdded(turn(
        30,
        // As typed: marked once its skill loads, below.
        Starter::User(UserMessage {
            parts: vec![Part::Text("/review the docs".into())],
            skill: None,
        }),
        TurnLife::Waiting,
        open(700),
        Vec::new(),
    )));
    changes.push(Change::TurnInserted {
        before: TurnId(30),
        turn: turn(
            31,
            Starter::Caf,
            TurnLife::Finished,
            ended(710, 710),
            vec![item(32, ended(710, 710), ItemKind::Note(Note::SessionGone))],
        ),
    });
    for life in [TurnLife::Waiting, TurnLife::Running, TurnLife::Stopping] {
        changes.push(Change::TurnLife {
            turn: TurnId(19),
            life,
            end: End::Open,
        });
    }
    changes.extend(
        [TurnLife::Finished, TurnLife::Stopped, TurnLife::CutOff]
            .into_iter()
            .chain(failures)
            .map(ending),
    );
    changes.extend([
        Change::TurnSkill {
            turn: TurnId(30),
            skill: "review".into(),
        },
        Change::TurnModel {
            turn: TurnId(19),
            model: ModelUsed {
                id: "opus[1m]".into(),
                name: Some("Opus (1M context)".into()),
            },
        },
        Change::ItemAdded {
            turn: TurnId(19),
            item: item(
                33,
                open(800),
                ItemKind::Tool(Box::new(tool(ToolKind::Execute, ToolStatus::Pending))),
            ),
        },
        Change::Appended {
            item: ItemId(20),
            text: " the docs.".into(),
        },
        Change::ToolChanged {
            item: ItemId(33),
            tool: Box::new({
                let mut gone = tool(ToolKind::Execute, ToolStatus::Cancelled);
                gone.stopped_by = Some(StoppedBy::Agent);
                gone
            }),
        },
        Change::OutputChanged {
            item: ItemId(33),
            from: 1,
            lines: vec!["50%".into(), "100%".into()],
            dropped: 1,
        },
        Change::ItemEnded {
            item: ItemId(20),
            end: End::At(wall(810)),
        },
        Change::Usage(Usage {
            used: 6000,
            size: 200_000,
            cost: None,
        }),
        Change::QuestionAsked(Question {
            id: QuestionId(34),
            window: open(820),
            kind: QuestionKind::Permission(Permission {
                tool: None,
                title: "Fetch docs.rs".into(),
                options: vec![PermissionOption {
                    id: OptionId("allow".into()),
                    label: "Allow".into(),
                    kind: OptionKind::AllowOnce,
                }],
            }),
        }),
        Change::QuestionGone(QuestionId(26)),
        Change::TurnSpent {
            turn: TurnId(19),
            usage: Box::new(turn_usage()),
        },
        Change::Spend(Box::new(spend())),
    ]);
    changes
}

/// One of every install and sign-in state, as agents' statuses.
fn agents() -> Vec<AgentStatus> {
    let installs = [
        InstallState::Host,
        InstallState::Unknown,
        InstallState::Missing { size: 626_797_331 },
        InstallState::Installing {
            done: 1_000_000,
            size: 626_797_331,
        },
        InstallState::Installed {
            version: "0.98.0".into(),
        },
        InstallState::Cannot(CannotInstall::Node {
            needs: 22,
            has: Some(20),
        }),
        InstallState::Cannot(CannotInstall::Node {
            needs: 22,
            has: None,
        }),
        InstallState::Cannot(CannotInstall::Npm),
        InstallState::Cannot(CannotInstall::Platform),
        InstallState::Cannot(CannotInstall::NoRecipe),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::Offline)),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::Corrupt)),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::NoSpace)),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::Stopped)),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::Patch(
            "acp-agent.js isn't the file this patch was written for".into(),
        ))),
        InstallState::Cannot(CannotInstall::Failed(InstallFailure::Other(
            "npm ERR! code EACCES".into(),
        ))),
    ];
    let sign_ins = [
        SignInState::Unknown,
        SignInState::SignedOut,
        SignInState::SigningIn(SignInLink {
            url: None,
            code: None,
            paste: false,
        }),
        SignInState::SigningIn(SignInLink {
            url: Some("https://claude.com/cai/oauth/authorize".into()),
            code: Some("ABCD-1234".into()),
            paste: true,
        }),
        SignInState::SignedIn(SignedInAs::Account),
        SignInState::SignedIn(SignedInAs::ApiKey),
        SignInState::SignedIn(SignedInAs::Gateway),
        SignInState::SignedIn(SignedInAs::Unknown),
    ];
    (installs
        .into_iter()
        .zip(sign_ins.into_iter().cycle())
        .enumerate())
    .map(|(at, (install, sign_in))| AgentStatus {
        settings: [
            KnownSettings::Unknown,
            KnownSettings::Learning,
            KnownSettings::Known(settings().offered),
            KnownSettings::Failed(LearnFailure::CouldNotStart {
                error: "No such file or directory (os error 2)".into(),
            }),
        ][at % 4]
            .clone(),
        name: AgentName(format!("agent-{at}")),
        // Both ways, and always while signing in, as the core says it.
        can_sign_in: matches!(sign_in, SignInState::SigningIn(_)) || at % 2 == 0,
        own_tools_off: at % 3 != 0,
        limits: if at % 2 == 0 {
            account_limits()
        } else {
            Default::default()
        },
        install,
        sign_in,
    })
    .collect()
}

/// Version 1: one of every message each way, and of everything in them.
fn version_1() -> Sample {
    let summary = ChatSummary {
        id: ChatId::from_number(1),
        agent: AgentName("claude".into()),
        cwd: "/work".into(),
        label: Some("Fix the tests".into()),
        shelf: Some(Shelf("work".into())),
        archived: None,
    };
    // Closed and still loaded: archived, and listed so.
    let archived = ChatSummary {
        id: ChatId::from_number(2),
        archived: Some(Wall(1_700_000_000_000)),
        ..summary.clone()
    };
    let open = |request, session, tools| FromViewer::Open {
        request: RequestNo(request),
        open: OpenRequest {
            agent: AgentName("claude".into()),
            cwd: "/work".into(),
            session,
            tools,
        },
    };
    let answer = |request, question, answer| FromViewer::Answer {
        request: RequestNo(request),
        question: QuestionId(question),
        answer,
    };
    let mut from_viewer = vec![
        FromViewer::Hello { min: 1, max: 1 },
        FromViewer::Watch {
            chat: ChatId::from_number(1),
            since: None,
        },
        FromViewer::Watch {
            chat: ChatId::from_number(1),
            since: Some(ChangeNo(5)),
        },
        FromViewer::Unwatch {
            chat: ChatId::from_number(1),
        },
        open(1, SessionChoice::New, Tools::caf(CafTool::ALL)),
        open(
            2,
            SessionChoice::Continue(AgentSessionId("s1".into())),
            Tools::none().with_skills(SkillChoice::only(["review"])),
        ),
        open(
            25,
            SessionChoice::New,
            Tools::none().with_skills(SkillChoice::None),
        ),
        FromViewer::Send {
            request: RequestNo(3),
            chat: ChatId::from_number(1),
            message: UserMessage::text("hi"),
        },
        FromViewer::Stop {
            request: RequestNo(4),
            chat: ChatId::from_number(1),
        },
        answer(5, 26, Answer::Permission(OptionId("allow".into()))),
        answer(6, 27, Answer::SlowToOpen(SlowChoice::KeepWaiting)),
        answer(7, 27, Answer::SlowToOpen(SlowChoice::Retry)),
        answer(8, 27, Answer::SlowToOpen(SlowChoice::Stop)),
        FromViewer::Close {
            request: RequestNo(9),
            chat: ChatId::from_number(1),
        },
        FromViewer::Unarchive {
            request: RequestNo(30),
            chat: ChatId::from_number(1),
        },
    ];
    let actions = [
        AgentAction::Install,
        AgentAction::StopInstall,
        AgentAction::SignIn,
        AgentAction::Paste("code#state".into()),
        AgentAction::StopSignIn,
        AgentAction::SignOut,
        AgentAction::LearnSettings,
        AgentAction::CheckAgain,
    ];
    from_viewer.extend((actions.into_iter().zip(10..)).map(|(action, request)| {
        FromViewer::Agent {
            request: RequestNo(request),
            agent: AgentName("claude".into()),
            action,
        }
    }));
    from_viewer.push(FromViewer::Set {
        request: RequestNo(21),
        chat: ChatId::from_number(1),
        choice: SettingChoice::effort("high"),
    });
    from_viewer.push(FromViewer::Restore {
        request: RequestNo(20),
        chat: ChatId::from_number(2),
        shelf: Shelf("work".into()),
    });
    from_viewer.extend([
        FromViewer::Usage {
            request: RequestNo(22),
            query: UsageQuery::new(wall(0), wall(86_400_000), "Europe/London"),
        },
        FromViewer::SetPrice {
            request: RequestNo(23),
            model: "claude-sonnet-5-5".into(),
            price: Some(model_price()),
        },
        FromViewer::SetPrice {
            request: RequestNo(24),
            model: "claude-haiku-5-5".into(),
            price: None,
        },
    ]);
    let mut usage = crate::shape::summary();
    usage.prices.push(PricedModel::new(
        "anthropic/claude-opus-5-5",
        ModelPrice::new(5.0, 25.0),
        PriceLayer::Bundled,
    ));
    let refused = [
        Refused::NoSuchChat,
        Refused::Closed,
        Refused::NoSuchAgent,
        Refused::RelativeFolder,
        Refused::Unsendable,
        Refused::QueueFull,
        Refused::Unsupported,
        Refused::CommandNotAlone,
        Refused::NoSuchQuestion,
        Refused::WrongAnswer,
        Refused::NothingToStop,
        Refused::NotInstallable,
        Refused::AlreadyInstalled,
        Refused::CannotSignIn,
        Refused::NotSigningIn,
        Refused::NotSaved,
        Refused::Loaded,
        Refused::BadShelf,
        Refused::OwnTools,
        Refused::NoSuchSetting,
        Refused::ReservedServer,
        Refused::SameServerName,
        Refused::ToolsNotServed,
        Refused::UnknownTool("trim_clip".into()),
    ];
    let outcomes = [
        Outcome::Opened(ChatId::from_number(1)),
        Outcome::Sent(TurnId(30)),
        Outcome::Done,
        Outcome::NotAllowed,
        Outcome::Gone,
        Outcome::CannotRestore(CannotRestore::InUse),
        Outcome::NoLedger,
        Outcome::PriceNotSet("Permission denied (os error 13)".into()),
        Outcome::BadQuery(BadQuery::Zone("Mars/Olympus".into())),
        Outcome::BadQuery(BadQuery::Period),
    ]
    .into_iter()
    .chain(refused.into_iter().map(Outcome::Refused));
    let mut to_viewer = vec![
        ToViewer::Welcome {
            version: 1,
            agents: vec![AgentName("claude".into())],
            chats: vec![summary.clone()],
            run: "7f3a9c2e".into(),
            may: Rights::new(true, false),
        },
        ToViewer::NoCommonVersion { min: 1, max: 1 },
        ToViewer::Chats(vec![summary, archived]),
        ToViewer::Picture {
            chat: chat(),
            latest: ChangeNo(5),
        },
        ToViewer::Changes {
            chat: ChatId::from_number(1),
            changes: (changes().into_iter().zip(6..))
                .map(|(change, no)| Numbered {
                    no: ChangeNo(no),
                    change,
                })
                .collect(),
        },
        ToViewer::Ended {
            chat: ChatId::from_number(1),
        },
        ToViewer::Agents(agents()),
        ToViewer::Saved(saved()),
        ToViewer::Skills {
            chat: ChatId::from_number(1),
            skills: skills(),
        },
        ToViewer::Usage {
            request: RequestNo(22),
            summary: Box::new(usage),
        },
    ];
    to_viewer.extend(
        (outcomes.zip(1..)).map(|(outcome, request)| ToViewer::Done {
            request: RequestNo(request),
            outcome,
        }),
    );
    Sample {
        version: 1,
        from_viewer,
        to_viewer,
    }
}

/// Skills from every source, and one that can't be used for every
/// reason.
fn skills() -> Vec<SkillInfo> {
    let problems = [
        SkillProblem::BadName,
        SkillProblem::NameMismatch {
            folder: "reviews".into(),
        },
        SkillProblem::NoDescription,
        SkillProblem::DescriptionTooLong,
        SkillProblem::TooBig,
        SkillProblem::Unsupported("allowed-tools".into()),
        SkillProblem::ShellLines,
        SkillProblem::NumberedArguments,
        SkillProblem::BadFrontmatter("mapping values are not allowed here".into()),
        SkillProblem::Unreadable("Permission denied (os error 13)".into()),
        SkillProblem::Missing,
    ];
    let mut skills = vec![
        SkillInfo::new("brand", "The app's house style.", SkillSource::Embedded),
        SkillInfo::new(
            "release",
            "Cut a release.",
            SkillSource::Folder("/opt/app/skills/release".into()),
        )
        .user_only(),
        SkillInfo::new(
            "notes",
            "Keep my notes.",
            SkillSource::Personal("/home/user/.agents/skills/notes".into()),
        )
        .model_only(),
        SkillInfo::new(
            "review",
            "Review the code.",
            SkillSource::Project("/work/.agents/skills/review".into()),
        )
        .with_argument_hint("[file]"),
    ];
    skills.extend(problems.into_iter().zip(1..).map(|(problem, no)| {
        // One found nowhere comes from nowhere.
        let source = if problem == SkillProblem::Missing {
            SkillSource::Nowhere
        } else {
            SkillSource::Folder(format!("/opt/app/skills/broken-{no}").into())
        };
        SkillInfo::new(format!("broken-{no}"), "", source).with_problem(problem)
    }));
    skills
}

/// Saved chats, one in each state, failed for every reason.
fn saved() -> Vec<SavedChat> {
    let header = |no| Header {
        chat: ChatId::from_number(no),
        agent: AgentName("claude".into()),
        profile: Some("claude-agent-acp".into()),
        cwd: "/work".into(),
        made: Wall(1_700_000_000_000),
        changed: Wall(1_700_000_060_000),
        label: Some("Fix the tests".into()),
        first: Some("Fix the tests".into()),
        turns: 3,
        closed: no == 2,
        archived: (no == 2).then_some(Wall(1_700_000_060_000)),
    };
    let failures = [
        CannotRestore::NotFound,
        CannotRestore::InUse,
        CannotRestore::Newer { version: 2 },
        CannotRestore::Damaged("a checksum doesn't match".into()),
        CannotRestore::AppData("missing field `title`".into()),
        CannotRestore::Store("No space left on device".into()),
    ];
    [SavedState::Saved, SavedState::Restoring, SavedState::Loaded]
        .into_iter()
        .chain(failures.into_iter().map(SavedState::Failed))
        .zip(1..)
        .map(|(state, no)| SavedChat {
            shelf: Shelf("work".into()),
            header: header(no),
            state,
        })
        .collect()
}

/// What to say when the sample no longer matches.
const CHANGED: &str = "version 1 of the viewer wire is no longer as samples/viewer/v1.json \
    says. What a version sends never changes: a change to version 1 needs a new version \
    (viewer::VERSIONS) with a sample of its own. Only while version 1 is unreleased may \
    `CAF_BLESS_SAMPLE=1 cargo test -p caf-core version_1` rewrite its sample";

/// Every change in `samples/viewer/v1.json` fits the chat its picture
/// shows, applied in order, as a viewer applies them: so an SDK can
/// follow the sample through.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a test that reads the sample: the core itself still does no I/O"
)]
fn version_1s_changes_all_fit_its_picture() {
    let kept = std::fs::read_to_string(path())
        .unwrap_or_else(|error| panic!("samples/viewer/v1.json: {error}"));
    let sample: Sample = serde_json::from_str(&kept).expect("the sample reads");
    let mut chats = std::collections::BTreeMap::new();
    let mut applied = 0;
    for message in &sample.to_viewer {
        match message {
            ToViewer::Picture { chat, .. } => {
                chats.insert(chat.id, chat.clone());
            }
            ToViewer::Changes { chat, changes } => {
                let whole = chats.get_mut(chat).expect("a picture before its changes");
                for numbered in changes {
                    whole.apply(&numbered.change).unwrap_or_else(|mismatch| {
                        panic!("change {} doesn't fit: {mismatch:?}", numbered.no.0)
                    });
                    applied += 1;
                }
            }
            _ => {}
        }
    }
    assert!(applied > 0, "the sample has changes");
}

/// `samples/viewer/v1.json` reads, and writes back as the same bytes:
/// nothing in version 1 is written differently. It holds one of every
/// message each way, and of every variant of every enum inside them.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a test that writes and reads the sample: the core itself still does no I/O"
)]
fn version_1_is_as_its_sample_says() {
    let path = path();
    if std::env::var_os("CAF_BLESS_SAMPLE").is_some() {
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the samples' folder");
        std::fs::write(&path, text(&version_1())).expect("the sample is written");
    }
    let kept = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("samples/viewer/v1.json: {error}"));
    let sample: Sample =
        serde_json::from_str(&kept).unwrap_or_else(|error| panic!("{CHANGED}: {error}"));
    assert!(text(&sample) == kept, "{CHANGED}");
    assert_eq!(sample.version, 1);
    let mut seen = Seen::default();
    sample
        .from_viewer
        .iter()
        .for_each(|each| seen.message_from(each));
    sample
        .to_viewer
        .iter()
        .for_each(|each| seen.message_to(each));
    let missing = seen.missing_on_the_wire();
    assert!(
        missing.is_empty(),
        "samples/viewer/v1.json lacks some of version 1: {missing:#?}"
    );
}
