//! Tool calls: what a tool did, whoever ran it.
//!
//! A chat's tool calls come from four places ([`Origin`]): CAF's own tools
//! (Read, Edit, Write and Bash), the app's tools, which CAF serves for it,
//! tools of other MCP servers the app gave the chat, and the agent's own,
//! such as Claude's web search. Each is one [`ToolCall`] in the record,
//! however many reports it arrived in.
//!
//! # One call, one item
//!
//! A call to a tool CAF serves arrives twice: the agent reports that it's
//! calling it, and the call itself reaches CAF's tool server. Whichever
//! comes first makes the item, and the other joins it. They're matched by
//! the agent's id for the call, which it sends with the MCP call (Claude
//! as `_meta["claudecode/toolUseId"]`; each profile says where), or, for an
//! agent that sends none, the oldest call it reported in that chat to the
//! same tool with the same input that nothing has joined yet. A report
//! that never gets a partner stays an item of its own.
//!
//! For a tool CAF serves, CAF's own record is the truth: it ran it, so its
//! [`Action`], input, result and status come from CAF, and the agent's
//! report adds only its id and when it started. For the other tools, the
//! agent's report is all there is.
//!
//! # Where it came from, for certain
//!
//! The [`Origin`] of a call CAF serves comes from the connection it
//! arrived on, which belongs to one chat. Any other's comes from what the
//! agent's adapter says of it, such as Claude's `_meta.claudeCode.toolName`.
//! Never from the call's title, nor anything else the model wrote.
//!
//! # The record and the model's answer
//!
//! What's kept here is what's useful to the user: a diff, a command's
//! output in colour. What the model is answered is what's useful to it,
//! and each tool says what that is (*later*, with the tools). For a tool
//! CAF runs, both come from the same run.
//!
//! # Jobs
//!
//! A call to a tool CAF serves may go on after the model is answered, as a
//! job, such as a command run in the background, or one that ran past its
//! timeout ([`ToolEvent::Detached`](crate::event::ToolEvent::Detached)).
//! It stays [`Running`](ToolStatus::Running), with its
//! [`job`](ToolCall::job), in the turn it started in, and:
//! - **its turn ending doesn't end it,** nor the user's Stop, which stops
//!   the turn and not its background work, nor its agent letting go of
//!   the call, nor a turn the agent started going quiet;
//! - **it ends by itself,** Done or Failed, and its chat's agent is told
//!   in a notice turn ([`Starter::Notice`](crate::chat::Starter::Notice)),
//!   sent as a message is: at once if no turn runs, else after; from the
//!   user's Stop on, it's held, and goes just before their next message;
//!   it never counts against the queue of messages;
//! - **or TaskStop stops it** ([`Action::Stop`]): Cancelled, stopped by
//!   the agent. TaskStop needs no one's leave, and stops only its own
//!   chat's jobs: any other job number is refused, "No task {id} in this
//!   conversation";
//! - **or its chat is closed or deleted** (Cancelled, stopped by the
//!   user), **put away, or CAF shuts down** (Failed, as the calls of a
//!   turn cut off then are), and the driver is told to stop it;
//! - **a restored chat has none:** a job saved running fails, as a call
//!   cut off does.
//!
//! # Caps
//!
//! Everything here is bounded, and anything cut says how much was kept of
//! how much ([`Cut`]):
//!
//! | What | Most kept | Which part |
//! | --- | --- | --- |
//! | [`Text`] | [`MOST_TEXT`] | its start |
//! | [`Output`] | [`MOST_OUTPUT`], each line a byte more than its text | its end, in whole lines of at most [`MOST_LINE`] |
//! | [`Diff`] | [`MOST_DIFF`], each line 64 bytes more than its text | whole hunks, then how many more; none past 10,000 lines changed |
//! | [`Image`] | [`MOST_IMAGE`] | all of it, or none, with its size |
//! | [`ToolCall::locations`] | [`MOST_LOCATIONS`] | the first |
//! | [`ToolCall::input`] | [`MOST_INPUT`] | its start |
//! | [`Piece::Unknown`] | [`MOST_INPUT`] | its start |

use serde::{Deserialize, Serialize};

use crate::chat::{AppItem, NoAppItems};
use crate::event::Exit;
use crate::ids::JobId;
use crate::skill::SkillChoice;

/// The most of a [`Text`] kept, in bytes: its start.
pub const MOST_TEXT: usize = 64 * 1024;
/// The most of an [`Output`] kept, in bytes: its end. Each line counts
/// its ending too, so a line costs at least a byte, and empty lines
/// can't make an output any longer than this many lines.
pub const MOST_OUTPUT: usize = 64 * 1024;
/// The longest line of an [`Output`], in bytes. A longer one is split
/// into lines this long, at character boundaries, before it's kept, so
/// dropping whole lines from the top always keeps an output under
/// [`MOST_OUTPUT`].
pub const MOST_LINE: usize = 16 * 1024;
/// The most of a [`Diff`] kept, in bytes of its lines' text.
pub const MOST_DIFF: usize = 256 * 1024;
/// The biggest [`Image`] kept whole, in bytes before base64.
pub const MOST_IMAGE: usize = 2 * 1024 * 1024;
/// The most [`Location`]s a call keeps.
pub const MOST_LOCATIONS: usize = 256;
/// The most of a call's raw input kept, in bytes of its JSON.
pub const MOST_INPUT: usize = 64 * 1024;

/// A tool call.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(concrete(A = NoAppItems), bound = "A: ts_rs::TS"))]
#[serde(bound = "A: AppItem")]
pub struct ToolCall<A: AppItem = NoAppItems> {
    /// What it's called, in a short line. The agent's own title for the
    /// tools it reports; for CAF's own tools, CAF's, from the action, such
    /// as "Read src/main.rs", since the agent's would be a name like
    /// `mcp__caf__Read`.
    pub title: String,
    /// What kind of tool it is: from the [`Action`] for CAF's own tools
    /// (see [`Action::kind`]), else as the agent says.
    pub kind: ToolKind,
    /// Where it is.
    pub status: ToolStatus,
    /// Whose tool it is.
    pub origin: Origin,
    /// What it does, as CAF reads it. For CAF's own tools, set once, when
    /// CAF has the call's whole input, and never changed: `None` until
    /// then, and for a call whose input never came whole. For any other,
    /// [`Action::Tool`] by the tool's name, once its [`origin`](Self::origin)
    /// is known: it changes only if the agent's permission request names
    /// the tool otherwise than its report did. `None` while whose tool it
    /// is isn't known, and for a call saved before CAF kept actions.
    pub action: Option<Action>,
    /// What it was given, as the model wrote it. If its JSON was longer
    /// than [`MOST_INPUT`], it's the start of that JSON as a string, and
    /// [`input_cut`](Self::input_cut) says so.
    pub input: Option<serde_json::Value>,
    /// How much of the input was kept, if it was cut.
    pub input_cut: Option<Cut>,
    /// What it gave back, in order.
    pub result: Vec<Piece>,
    /// The files, and places in them, it's about, for a viewer to open:
    /// from the action for CAF's own tools, else as the agent says. At
    /// most [`MOST_LOCATIONS`].
    pub locations: Vec<Location>,
    /// How many more locations there were than were kept.
    pub locations_cut: u64,
    /// Whether it was allowed, and by whom.
    pub decision: Decision,
    /// The app's own item for this call, such as the map move one of its
    /// tools made: set once, as a call to one of the app's own tools ends,
    /// and only on such a call. The model never sees it.
    pub app: Option<A>,
    /// Who stopped it, for a call to a tool CAF serves that ended
    /// [`Cancelled`](ToolStatus::Cancelled), or is being stopped: one
    /// still [`Running`](ToolStatus::Running) with it set is stopping, and
    /// keeps it if it ends Cancelled, or loses it if it had finished first
    /// and ends Done or Failed. `None` for any other, and for a call saved
    /// before CAF kept it.
    #[serde(default)]
    pub stopped_by: Option<StoppedBy>,
    /// The job it became, if it went on after the model was answered
    /// ([`ToolEvent::Detached`](crate::event::ToolEvent::Detached)), such
    /// as a command run in the background: it stays
    /// [`Running`](ToolStatus::Running), past the end of its turn, until
    /// it ends by itself or is stopped. The number names nothing after
    /// its run. `None` for any other call, and for one saved before CAF
    /// kept jobs.
    #[serde(default)]
    pub job: Option<JobId>,
}

/// Who stopped a call that ended [`Cancelled`](ToolStatus::Cancelled). A
/// background job closed with its chat was stopped by the user, and one
/// TaskStop stopped, by the agent.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum StoppedBy {
    /// The user: they stopped its turn, or closed or deleted its chat. A
    /// turn that ends by itself, or is cut off as its chat is put away or
    /// CAF shuts down, fails the calls still open in it instead, with no
    /// one said to have stopped them.
    User,
    /// The agent, cancelling it while its turn wasn't being stopped, or its
    /// connection to CAF's tools closing.
    Agent,
}

/// What a tool says of itself: what the policy decides on, and what kind
/// of tool its calls are. Every tool CAF serves has hints: CAF's own (see
/// [`CafTool::hints`]) and the app's, which give theirs as they're
/// registered.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Hints {
    /// It only reads: it changes nothing anywhere.
    pub read_only: bool,
    /// It may change or delete what was there, not only add to it.
    pub destructive: bool,
    /// It reaches beyond the app and the chat's folder, such as the web
    /// or any command.
    pub open_world: bool,
    /// The kind of tool its calls are, for icons and counting.
    pub kind: ToolKind,
}

/// One of the app's own tools, as the core knows it: everything about it
/// but its input's type, which only the app's code knows. The tools
/// driver gives the core these as it starts
/// ([`Serving::app_tools`](crate::event::Serving::app_tools)).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AppToolSpec {
    /// Its name, as the model calls it: `[A-Za-z0-9_-]`, at most
    /// [`MOST_TOOL_NAME`] bytes, never one of CAF's own (in any case).
    pub name: String,
    /// What it's called in general, such as "Trim a clip". Each call's own
    /// title comes with it ([`ToolEvent::Called`](crate::event::ToolEvent::Called)).
    pub title: String,
    /// What it says of itself.
    pub hints: Hints,
    /// Whether it shows what it would do before it's asked about
    /// ([`ToolDirective::Preview`](crate::directive::ToolDirective::Preview)).
    pub previews: bool,
    /// What it does, for the model. Recordings made before it was added
    /// read as empty.
    #[serde(default)]
    pub description: String,
    /// Its input's JSON Schema: an object's. Recordings made before it was
    /// added read as `null`.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "unknown"))]
    pub schema: serde_json::Value,
}

impl AppToolSpec {
    /// The app's tool `name`, called `title` in general, saying `hints` of
    /// itself, and showing what it would do before it's asked about if it
    /// `previews`.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        title: impl Into<String>,
        hints: Hints,
        previews: bool,
    ) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            hints,
            previews,
            description: String::new(),
            schema: serde_json::Value::Null,
        }
    }

    /// The same, doing what `description` says, taking input of `schema`:
    /// what the agent is shown of it, with the rest
    /// ([`AppListing`](crate::mcp::AppListing)).
    #[must_use]
    pub fn with_definition(
        mut self,
        description: impl Into<String>,
        schema: serde_json::Value,
    ) -> Self {
        self.description = description.into();
        self.schema = schema;
        self
    }
}

/// A fingerprint of a tool's definition as CAF lists it to the agent: the
/// SHA-256 of its JSON, its keys sorted, in lowercase hex. Two definitions
/// with the same fingerprint read the same to the agent
/// ([`mcp::fingerprint`](crate::mcp::fingerprint)).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Fingerprint(pub String);

/// What a chat's agent session was given of one tool CAF serves.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GivenTool {
    /// Its definition as the session first had it: what the agent holds of
    /// it for the session's life, whatever it's served since.
    pub first: Fingerprint,
    /// Its definition as it was last served, when the chat was last
    /// opened: what [`Note::ToolsChanged`](crate::chat::Note::ToolsChanged)
    /// is said against, so it's said once a change.
    pub last: Fingerprint,
    /// Whether it was served when the chat was last opened: one that
    /// stopped being is said to be removed once, as the chat is next
    /// opened, and kept, as the session still knows it. A record written
    /// without it reads as served.
    #[serde(default = "served")]
    pub served: bool,
}

/// What [`GivenTool::served`] reads as if it isn't written.
fn served() -> bool {
    true
}

impl GivenTool {
    /// A tool first had as `first`, and last served as `last`, as it's
    /// served still.
    #[must_use]
    pub fn new(first: Fingerprint, last: Fingerprint) -> Self {
        Self {
            first,
            last,
            served: true,
        }
    }
}

/// What a chat's agent session was given of the tools CAF serves it, its
/// own and the app's, by name: kept with the chat
/// ([`Saved::given`](crate::save::Saved::given)), so a restore can tell
/// the agent which have changed since.
///
/// It only grows for the session's life: a tool is added as it's first
/// served, and kept if it stops being. It starts again, from what's served
/// then, whenever the chat's agent session does.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GivenTools {
    /// Each tool, by the name it's served by (CAF's own, such as `Bash`,
    /// or the app's).
    pub tools: std::collections::BTreeMap<String, GivenTool>,
    /// The session began before CAF kept what it was given, as a chat
    /// saved by an older CAF did: what it first had isn't known, so each
    /// tool's `first` is only what it was served when CAF began keeping
    /// it, and the agent is told of every tool each time the session is
    /// opened again, for the rest of its life. A record written without it
    /// reads as known.
    #[serde(default)]
    pub first_unknown: bool,
}

/// A tool, as a note names it: by its name, as the agent calls it, and its
/// title, as the user reads it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ToolNamed {
    /// Its name, as it's served (such as `edit_project`).
    pub name: String,
    /// Its title, such as "Edit the project".
    pub title: String,
}

impl ToolNamed {
    /// The tool `name`, titled `title`.
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
        }
    }
}

/// The longest name of an app's tool, in bytes: Claude names a tool
/// `mcp__caf__` and its name, and a tool's whole name may be at most 64.
pub const MOST_TOOL_NAME: usize = 54;

/// A tool CAF serves: one of its own, or one of the app's, by name.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum ServedTool {
    /// One of CAF's own.
    Caf(CafTool),
    /// One of the app's own.
    App(String),
}

/// The tools CAF serves a chat ([`OpenChat::tools`](crate::OpenChat::tools)):
/// none by default. They aren't saved: the host gives them again when it
/// restores the chat ([`RestoreChat::tools`](crate::RestoreChat::tools)).
///
/// A chat given Bash is served TaskStop too, just after it, as Bash's
/// background jobs need it; and so is one given any of the app's tools,
/// which may answer early and go on as jobs, after CAF's others. A chat
/// with skills is served Skill ([`CafTool::Skill`]), last of CAF's, even
/// if it's given none of CAF's others.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Tools {
    /// CAF's own tools to serve, in the order given, each once.
    pub caf: Vec<CafTool>,
    /// The app's own tools to serve, by name, in the order given, each
    /// once: served after CAF's. Each must be one the app registered
    /// ([`Serving::app_tools`](crate::event::Serving::app_tools)), or the
    /// chat is refused ([`Refused::UnknownTool`](crate::Refused::UnknownTool)).
    /// Recordings made before it was added read as none.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<Vec<String>>", optional))]
    pub app: Vec<String>,
    /// Which of the app's skills it may use ([`skill`](crate::skill)): all
    /// of them, by default. Recordings made before it was added read as
    /// the default.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<SkillChoice>", optional))]
    pub skills: SkillChoice,
}

impl Tools {
    /// No tools.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// These of CAF's own tools, each once, in the order given.
    #[must_use]
    pub fn caf(tools: impl IntoIterator<Item = CafTool>) -> Self {
        let mut caf = Vec::new();
        for tool in tools {
            if !caf.contains(&tool) {
                caf.push(tool);
            }
        }
        Self {
            caf,
            app: Vec::new(),
            skills: SkillChoice::All,
        }
    }

    /// These and the app's own tools named `names`, each once, in the
    /// order given.
    #[must_use]
    pub fn and_app<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        for name in names {
            let name = name.into();
            if !self.app.contains(&name) {
                self.app.push(name);
            }
        }
        self
    }

    /// The same, choosing these of the app's skills.
    #[must_use]
    pub fn with_skills(mut self, skills: SkillChoice) -> Self {
        self.skills = skills;
        self
    }

    /// Whether there are none of CAF's tools or the app's. Skills don't
    /// count: whether a chat has any is known only once they're read.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.caf.is_empty() && self.app.is_empty()
    }

    /// CAF's own tools as a chat given these, and the app's if `app`, is
    /// served them: each once, in order, with TaskStop just after Bash if
    /// Bash is given and it isn't, or else last if the chat has the app's
    /// tools. Never Skill, which CAF adds once it's read the chat's skills.
    pub(crate) fn served(tools: impl IntoIterator<Item = CafTool>, app: bool) -> Vec<CafTool> {
        let mut caf = Self::caf(tools).caf;
        // Skill is CAF's to serve, to a chat with skills, never the app's.
        caf.retain(|&tool| tool != CafTool::Skill);
        if !caf.contains(&CafTool::TaskStop) {
            match caf.iter().position(|&tool| tool == CafTool::Bash) {
                Some(at) => caf.insert(at + 1, CafTool::TaskStop),
                None if app => caf.push(CafTool::TaskStop),
                None => {}
            }
        }
        caf
    }
}

/// What kind of tool a call is, for an icon and for counting ("Read 3
/// files").
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum ToolKind {
    /// Reading files.
    Read,
    /// Changing files.
    Edit,
    /// Deleting files.
    Delete,
    /// Moving files.
    Move,
    /// Searching.
    Search,
    /// Running a command.
    Execute,
    /// Thinking it through.
    Think,
    /// Fetching from the web.
    Fetch,
    /// Anything else.
    #[default]
    Other,
}

/// Where a tool call is.
///
/// Every call ends Done, Failed, Refused or Cancelled: when its turn ends,
/// one still Pending, Asking or Running is Cancelled if the user stopped
/// the turn, and Failed otherwise, and so is one a restored chat was cut
/// off in. But for a background job ([`ToolCall::job`]), which runs on
/// past its turn: see [the jobs](crate::tool#jobs). And but for a call to
/// a tool CAF serves that's running as its turn ends: it's stopped, and
/// stays Running, with [`stopped_by`](ToolCall::stopped_by) set if the
/// user stopped the turn, until the tools driver says how it ended, as
/// only it knows whether the work stopped or had finished: Cancelled (or
/// Failed, if the turn failed under it) if it stopped, Done or Failed as
/// it went if it had finished. Within 10 seconds, it ends so all the same.
/// One the agent says failed while the user stops its turn was
/// cancelled, as an agent of ACP's first version, such as Claude's, has
/// no other word for it. Once a call has ended it stays so, whatever the
/// agent says of it after, though what it gave back may still come.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum ToolStatus {
    /// Not started yet: reported, or waiting for the policy.
    Pending,
    /// Waiting for the user: its permission question is open.
    Asking,
    /// Running: or, with [`stopped_by`](ToolCall::stopped_by) set,
    /// stopping, until the tools driver says how it ended. A viewer shows
    /// that as "Stopping…".
    Running,
    /// Finished.
    Done,
    /// Went wrong: why is a [`Piece::Text`], or its turn failed under it.
    Failed,
    /// Not allowed, by the policy or the user. It never ran.
    Refused,
    /// Stopped: the user stopped its turn, or the agent cancelled it.
    Cancelled,
}

impl ToolStatus {
    /// Whether it has ended: Done, Failed, Refused or Cancelled.
    #[must_use]
    pub fn ended(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Refused | Self::Cancelled
        )
    }
}

/// Whose tool a call is.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum Origin {
    /// One of CAF's own tools.
    Caf(CafTool),
    /// One of the app's tools, which CAF serves for it, by its name.
    App(String),
    /// A tool of an MCP server the app gave the chat.
    Server {
        /// The server's name, as the app gave it.
        server: String,
        /// The tool's name.
        tool: String,
    },
    /// The agent's own tool, by the agent's name for it, such as
    /// `WebSearch`.
    Agent(String),
    /// Not recorded: a call saved before CAF kept where calls came from.
    NotRecorded,
}

/// One of CAF's own tools.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum CafTool {
    /// Reads a file.
    Read,
    /// Changes part of a file.
    Edit,
    /// Writes a whole file.
    Write,
    /// Runs a command.
    Bash,
    /// Stops one of the chat's background jobs. Served with Bash.
    TaskStop,
    /// Uses one of the chat's skills ([`skill`](crate::skill)). Never
    /// chosen: served to every chat with skills, and to no other, so it's
    /// not in [`CafTool::ALL`].
    Skill,
}

impl CafTool {
    /// What it says of itself: Read, TaskStop and Skill are read-only,
    /// Edit and Write destructive, Bash destructive and open-world; and
    /// their kinds, Skill's being Read.
    #[must_use]
    pub fn hints(self) -> Hints {
        let (read_only, destructive, open_world) = match self {
            CafTool::Read | CafTool::TaskStop | CafTool::Skill => (true, false, false),
            CafTool::Edit | CafTool::Write => (false, true, false),
            CafTool::Bash => (false, true, true),
        };
        let kind = match self {
            CafTool::Read | CafTool::Skill => ToolKind::Read,
            CafTool::Edit | CafTool::Write => ToolKind::Edit,
            CafTool::Bash => ToolKind::Execute,
            CafTool::TaskStop => ToolKind::Other,
        };
        Hints {
            read_only,
            destructive,
            open_world,
            kind,
        }
    }

    /// Every one of CAF's own tools an app may give a chat: all but
    /// Skill, which CAF gives a chat with skills.
    pub const ALL: [Self; 5] = [
        Self::Read,
        Self::Edit,
        Self::Write,
        Self::Bash,
        Self::TaskStop,
    ];

    /// The tool CAF serves as `name`, such as `Read`, if it's one of its
    /// own: Skill included.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        (Self::ALL.into_iter())
            .chain([Self::Skill])
            .find(|tool| tool.name() == name)
    }

    /// Its name, as CAF serves it, such as `Read`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Edit => "Edit",
            Self::Write => "Write",
            Self::Bash => "Bash",
            Self::TaskStop => "TaskStop",
            Self::Skill => "Skill",
        }
    }
}

/// What a call does, as CAF reads it.
///
/// Paths are absolute, worked out against the chat's folder before
/// anything runs, so an action says exactly which file, whatever `..` the
/// model wrote; one that isn't UTF-8 is refused.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum Action {
    /// Read a file.
    Read {
        /// The file.
        path: String,
        /// Which lines, if not all.
        lines: Option<Lines>,
    },
    /// Change part of a file. What changes is its [`Diff`].
    Edit {
        /// The file.
        path: String,
    },
    /// Write a whole file, new or over what was there.
    Write {
        /// The file.
        path: String,
    },
    /// Run a command.
    Run {
        /// The command, as the model wrote it.
        command: String,
        /// The folder it runs in: the chat's shell folder, where its last
        /// command's shell ended, from the chat's folder at first.
        folder: String,
        /// Whether the model asked for it to run in the background: the
        /// model is answered as it starts, and the call goes on as a job
        /// ([`ToolCall::job`]).
        background: bool,
    },
    /// Stop one of the chat's background jobs.
    Stop {
        /// The job.
        job: JobId,
    },
    /// Use one of the chat's skills: what's given it, if anything, is the
    /// call's [`input`](ToolCall::input)'s `args`.
    UseSkill {
        /// The skill, by name, as the model wrote it.
        skill: String,
    },
    /// Any tool that isn't CAF's own: its input is the call's
    /// [`input`](ToolCall::input).
    Tool {
        /// Its name.
        name: String,
    },
}

impl Action {
    /// The kind of tool that does it: Read and UseSkill are
    /// [`ToolKind::Read`], Edit and Write are [`ToolKind::Edit`], Run is
    /// [`ToolKind::Execute`], and Stop and another tool are
    /// [`ToolKind::Other`].
    #[must_use]
    pub fn kind(&self) -> ToolKind {
        match self {
            Self::Read { .. } | Self::UseSkill { .. } => ToolKind::Read,
            Self::Edit { .. } | Self::Write { .. } => ToolKind::Edit,
            Self::Run { .. } => ToolKind::Execute,
            Self::Stop { .. } | Self::Tool { .. } => ToolKind::Other,
        }
    }
}

/// A range of lines in a file, numbered from 1, both ends included.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Lines {
    /// The first.
    pub first: u64,
    /// The last, if not the file's end.
    pub last: Option<u64>,
}

/// A file a call is about, and the line, if it's about one.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Location {
    /// The file, as an absolute path.
    pub path: String,
    /// The line, numbered from 1.
    pub line: Option<u64>,
}

/// One piece of what a call gave back.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum Piece {
    /// Plain text, such as a file read.
    Text(Text),
    /// A file's change.
    Diff(Diff),
    /// A command's output. A call has at most one, and while it runs,
    /// [`Change::OutputChanged`](crate::Change::OutputChanged) changes it.
    /// It ends with its call: [`Ending::Unknown`] if nothing said how.
    Output(Output),
    /// A picture.
    Image(Image),
    /// A file or web address it points to.
    Link(Link),
    /// A piece of a kind CAF can't read yet, kept as it came.
    Unknown(crate::chat::Unknown),
}

/// Plain text.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Text {
    /// The text: its start, at most [`MOST_TEXT`].
    pub text: String,
    /// How much was kept, if it was cut.
    pub cut: Option<Cut>,
}

/// How much of something was kept, in bytes, when it was cut.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Cut {
    /// What was kept.
    pub kept: u64,
    /// What there was.
    pub total: u64,
}

/// One file's change, as hunks: runs of changed lines, with three lines
/// either side as they were, as `git diff` shows them.
///
/// CAF works the hunks out, from the file before and after, whether CAF
/// made the change or the agent sent both; viewers draw them as they
/// are, and never compare texts.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Diff {
    /// The file, as an absolute path.
    pub path: String,
    /// Whether the change makes the file: there was none before. For a
    /// change the agent reports, that it sent nothing of the file before,
    /// as Claude's adapter does first for a Write, whether or not there
    /// was a file, and for a hunk that only adds lines: its next report
    /// of the call usually replaces the diff with the whole truth.
    pub new_file: bool,
    /// How many lines it adds, in all its hunks, kept or not.
    pub added: u64,
    /// How many it removes, likewise.
    pub removed: u64,
    /// Its hunks, in order: whole ones, up to [`MOST_DIFF`].
    pub hunks: Vec<Hunk>,
    /// How many hunks weren't kept.
    pub more: u64,
}

/// A run of changed lines, with those around it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Hunk {
    /// Its lines, in order.
    pub lines: Vec<DiffLine>,
}

/// One line of a hunk.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DiffLine {
    /// Whether it was kept, added or removed.
    pub change: LineChange,
    /// Its number in the file before, numbered from 1: none if added.
    ///
    /// For a change the agent reports, numbered within what it sent,
    /// which may be only part of the file, as Claude's diffs of a hunk or
    /// an edit's text are; and if the agent gave, in the same place in
    /// the call's [`locations`](ToolCall::locations), where that part is
    /// in the file after, from there, both before and after. The numbers
    /// after are then the file's; those before are too, unless an earlier
    /// part of the change added or removed lines.
    pub old: Option<u64>,
    /// Its number in the file after: none if removed. Numbered as
    /// [`old`](Self::old) says.
    pub new: Option<u64>,
    /// The line, without its ending.
    pub text: String,
}

/// What happened to a line.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum LineChange {
    /// As it was, shown around the changes.
    Kept,
    /// Added.
    Added,
    /// Removed.
    Removed,
}

/// A command's output, as its terminal showed it.
///
/// Its colours are kept, as the terminal's codes for them (SGR); its
/// cursor's movements are worked out before it's kept, so a progress bar
/// is its latest line, not every redraw of it. Kept as lines, the last
/// [`MOST_OUTPUT`] bytes of them, none longer than [`MOST_LINE`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Output {
    /// The lines kept, without their endings.
    pub lines: Vec<String>,
    /// How many lines before them weren't kept.
    pub dropped: u64,
    /// How it ended: `None` while it runs.
    pub ending: Option<Ending>,
}

/// How a command ended.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum Ending {
    /// It exited, as this says.
    Exited(Exit),
    /// It ended, but not saying how, as an agent's own commands can.
    Unknown,
}

/// A picture.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Image {
    /// Its type, such as `image/png`.
    pub mime: String,
    /// Its bytes, in base64: none if it was bigger than [`MOST_IMAGE`].
    pub data: Option<String>,
    /// Its size, in bytes before base64.
    pub size: u64,
}

/// A file or web address a call points to.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Link {
    /// The address.
    pub uri: String,
    /// What it's called.
    pub name: String,
}

/// Whether a call was allowed, and by whom.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum Decision {
    /// Not decided yet.
    Undecided,
    /// It needed no permission, such as a call the agent made without
    /// asking.
    NotAsked,
    /// Allowed.
    Allowed(DecidedBy),
    /// Refused.
    Refused(DecidedBy),
    /// Not recorded: a call saved before CAF kept who decided.
    NotRecorded,
}

/// Who decided.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum DecidedBy {
    /// The policy, with its reason, if it gave one.
    Policy {
        /// Why, in a line.
        reason: Option<String>,
    },
    /// The user, choosing this option of the question.
    User {
        /// The option's label, as the question showed it.
        option: String,
    },
}

impl Text {
    /// `text`, cut to its first [`MOST_TEXT`] bytes, at a character
    /// boundary, if it's longer.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        let (text, cut) = start_of(text.into(), MOST_TEXT);
        Self { text, cut }
    }
}

impl Image {
    /// A picture of type `mime`, such as `image/png`, from its bytes: kept
    /// whole, in base64, if it's at most [`MOST_IMAGE`] bytes, and only
    /// its size otherwise.
    #[must_use]
    pub fn new(mime: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            mime: mime.into(),
            data: (bytes.len() <= MOST_IMAGE).then(|| base64(bytes)),
            size: bytes.len() as u64,
        }
    }

    /// A picture of type `mime` from its bytes in base64, `data`, as an
    /// agent sends one: kept whole if it's at most [`MOST_IMAGE`] bytes
    /// before base64, and only its size otherwise.
    #[must_use]
    pub fn from_base64(mime: impl Into<String>, data: impl Into<String>) -> Self {
        image(mime.into(), data.into())
    }
}

impl Output {
    /// The end of a command's output, `ending`, as a runner gives it in
    /// [`ToolEvent::Finished`](crate::event::ToolEvent::Finished): its
    /// lines came as it ran.
    #[must_use]
    pub fn ended(ending: Ending) -> Self {
        Self {
            lines: Vec::new(),
            dropped: 0,
            ending: Some(ending),
        }
    }
}

impl Location {
    /// The file at `path`, an absolute path, and the line, numbered from
    /// 1, if it's about one.
    #[must_use]
    pub fn new(path: impl Into<String>, line: Option<u64>) -> Self {
        Self {
            path: path.into(),
            line,
        }
    }
}

/// `bytes` in standard base64, with padding.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for at in 0..4 {
            if at <= chunk.len() {
                text.push(char::from(DIGITS[(n >> (18 - 6 * at)) as usize & 63]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

impl Diff {
    /// The change to the file at `path` from `before`, `None` if there was
    /// no file, to `after`: its hunks, with three lines either side as
    /// they were, whole ones up to [`MOST_DIFF`], each line counting its
    /// text and 64 bytes more. Lines are compared whole, their endings
    /// included, and kept without them, with nothing in them hidden, as an
    /// agent's text is: a control character or one that reorders text
    /// shows as a code.
    ///
    /// Working out hunks takes time that grows with the square of the
    /// lines changed, so past 10,000 lines between the two files, not
    /// counting those the same at either end, it isn't done (and past
    /// 10,000 between all the diffs of one report of a call, for those
    /// after): the diff has
    /// no hunks and one [`more`](Self::more), and says it removes every
    /// one of those lines of `before` and adds every one of `after`.
    #[must_use]
    pub fn new(path: impl Into<String>, before: Option<&str>, after: &str) -> Self {
        let mut budget = MOST_DIFF_WORK;
        Self::within(path, before, after, &mut budget)
    }

    /// [`Diff::new`], its hunks worked out only if the lines to compare fit
    /// in `budget`, which they then use up: what the diffs of one report
    /// share.
    pub(crate) fn within(
        path: impl Into<String>,
        before: Option<&str>,
        after: &str,
        budget: &mut usize,
    ) -> Self {
        use similar::DiffableStr as _;
        // Lines as the diff splits them: `\r\n`, `\n`, or `\r` alone ends
        // one.
        let old = before.unwrap_or_default().tokenize_lines();
        let new = after.tokenize_lines();
        let same_start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let same_end = (old[same_start..].iter().rev())
            .zip(new[same_start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed = old.len() - same_start - same_end;
        let added = new.len() - same_start - same_end;
        if removed + added > *budget {
            return Self {
                path: path.into(),
                new_file: before.is_none(),
                added: added as u64,
                removed: removed as u64,
                hunks: Vec::new(),
                more: 1,
            };
        }
        *budget -= removed + added;
        let diff = similar::TextDiff::from_lines(before.unwrap_or_default(), after);
        let (mut added, mut removed) = (0, 0);
        let mut hunks = Vec::new();
        for group in diff.grouped_ops(CONTEXT) {
            let mut lines = Vec::new();
            for op in &group {
                for change in diff.iter_changes(op) {
                    let (change_of, old, new) = match change.tag() {
                        similar::ChangeTag::Equal => {
                            (LineChange::Kept, change.old_index(), change.new_index())
                        }
                        similar::ChangeTag::Delete => {
                            removed += 1;
                            (LineChange::Removed, change.old_index(), None)
                        }
                        similar::ChangeTag::Insert => {
                            added += 1;
                            (LineChange::Added, None, change.new_index())
                        }
                    };
                    let text = change.value();
                    let text = text.strip_suffix('\n').unwrap_or(text);
                    let text = text.strip_suffix('\r').unwrap_or(text);
                    lines.push(DiffLine {
                        change: change_of,
                        old: old.map(|at| at as u64 + 1),
                        new: new.map(|at| at as u64 + 1),
                        text: crate::core::unhidden(text),
                    });
                }
            }
            hunks.push(Hunk { lines });
        }
        let mut size = 0;
        let kept = (hunks.iter())
            .take_while(|hunk| {
                size += (hunk.lines.iter())
                    .map(|line| line.text.len() + LINE_COST)
                    .sum::<usize>();
                size <= MOST_DIFF
            })
            .count();
        let more = (hunks.len() - kept) as u64;
        hunks.truncate(kept);
        Self {
            path: path.into(),
            new_file: before.is_none(),
            added,
            removed,
            hunks,
            more,
        }
    }
}

impl Diff {
    /// Numbers its lines as if it started at line `first` of the file, both
    /// before and after: for an agent's diff of only part of a file, such
    /// as Claude's, one for each hunk, with where it is in the file after.
    pub(crate) fn number_from(&mut self, first: u64) {
        let by = first.saturating_sub(1);
        for line in self.hunks.iter_mut().flat_map(|hunk| &mut hunk.lines) {
            line.old = line.old.map(|old| old.saturating_add(by));
            line.new = line.new.map(|new| new.saturating_add(by));
        }
    }
}

impl<A: AppItem> ToolCall<A> {
    /// Says its command's output ended, if it has: [`Ending::Unknown`], if
    /// nothing said how, as with an agent's own terminal.
    pub(crate) fn settle_output(&mut self) {
        if !self.status.ended() {
            return;
        }
        for piece in &mut self.result {
            if let Piece::Output(output) = piece
                && output.ending.is_none()
            {
                output.ending = Some(Ending::Unknown);
            }
        }
    }
}

/// What a call the agent reports does, as CAF knows it from whose tool it
/// is, `origin`: the tool, by its name, for any tool but CAF's own, whose
/// actions CAF reads itself from their input. `None` if that isn't known.
pub(crate) fn reported_action(origin: &Origin) -> Option<Action> {
    match origin {
        Origin::App(name) | Origin::Agent(name) | Origin::Server { tool: name, .. } => {
            Some(Action::Tool { name: name.clone() })
        }
        Origin::Caf(_) | Origin::NotRecorded => None,
    }
}

/// The lines kept as they were either side of a diff's changes.
const CONTEXT: usize = 3;

/// The most lines, of both files, a diff's hunks are worked out for, not
/// counting those the same at either end.
pub(crate) const MOST_DIFF_WORK: usize = 10_000;

/// What each line of a diff counts against [`MOST_DIFF`] beyond its text:
/// about what keeping it costs, its numbers and its change.
const LINE_COST: usize = 64;

/// `text`'s first `most` bytes, at a character boundary, and how much was
/// kept if that's not all of it.
fn start_of(mut text: String, most: usize) -> (String, Option<Cut>) {
    if text.len() <= most {
        return (text, None);
    }
    let total = text.len() as u64;
    text.truncate(text.floor_char_boundary(most));
    let kept = text.len() as u64;
    (text, Some(Cut { kept, total }))
}

/// A call's raw input, capped: if its JSON is longer than [`MOST_INPUT`],
/// the start of that JSON as a string, and how much of it was kept.
pub(crate) fn capped_input(input: serde_json::Value) -> (serde_json::Value, Option<Cut>) {
    let json = input.to_string();
    if json.len() <= MOST_INPUT {
        return (input, None);
    }
    let (start, cut) = start_of(json, MOST_INPUT);
    (serde_json::Value::String(start), cut)
}

/// An image of type `mime`, `data` in base64: kept whole if it's at most
/// [`MOST_IMAGE`] bytes, and only its size otherwise.
pub(crate) fn image(mime: String, data: String) -> Image {
    // What base64 of this length decodes to: whitespace and padding
    // don't count.
    let digits = data
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        .count();
    let size = (digits * 3 / 4) as u64;
    Image {
        mime,
        data: (size <= MOST_IMAGE as u64).then_some(data),
        size,
    }
}

/// `locations`, the first [`MOST_LOCATIONS`] of them, and how many more
/// there were.
pub(crate) fn capped_locations(mut locations: Vec<Location>) -> (Vec<Location>, u64) {
    let more = locations.len().saturating_sub(MOST_LOCATIONS) as u64;
    locations.truncate(MOST_LOCATIONS);
    (locations, more)
}

#[cfg(test)]
mod tests;

/// What `lines` of an [`Output`] cost of [`MOST_OUTPUT`], in bytes: each
/// one's text and its ending.
pub(crate) fn output_size<'a>(lines: impl IntoIterator<Item = &'a String>) -> usize {
    lines.into_iter().map(|line| line.len() + 1).sum()
}
