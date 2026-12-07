//! Running CAF live: its steps go into the book, each checked against two
//! replays, of the steps' own events and of the recording's lines
//! ([`Check`]). Chats are kept in a file store, on one shelf
//! ([`SHELF`]), listed as CAF starts, so a restarted debugger offers to
//! restore them. Usage goes in a usage ledger, and the page may read its
//! summaries and set prices: the debugger is CAF's own app. Chats given
//! CAF's tools are given its example skill, [`SUMMARISE`], too.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use caf_core::agent::AgentSpec;
use caf_core::event::{Event, HostCommand, StorageEvent};
use caf_core::host::Grouping;
use caf_core::save::RestoreChat;
use caf_core::skill::SkillChoice;
use caf_core::time::Now;
use caf_core::tool::{CafTool, Tools};
use caf_core::{ChatId, Core, Host, NoAppItems, OpenChat, Shelf};
use caf_driver_tokio::viewer::ViewerRules;
use caf_driver_tokio::{
    AppTool, AppTools, Caf, Config, Done, EmbeddedSkill, Relay, Running, Skills, Step as CafStep,
    Steps, ToolsConfig, UsageConfig, tool,
};
use caf_save::{FileStore, Store};
use serde_json::value::RawValue;
use tokio::sync::mpsc;

use crate::inspector::{Check, Mode, Step};
use crate::replay::{Base, take, to_json};
use crate::steps::{Book, Diverged};

/// CAF, running, with its steps going into a book.
pub struct Live {
    /// CAF.
    pub caf: Caf,
    /// CAF's task: done once it has shut down.
    pub running: Running,
    /// Its steps.
    pub book: Arc<Book>,
    /// What viewers may do.
    pub rules: Arc<ViewerRules>,
    /// The recording, if CAF could make it.
    pub recording: Option<PathBuf>,
    /// The folder chats are kept in, if they're kept.
    pub store: Option<PathBuf>,
    /// The usage ledger's folder, if there's a ledger.
    pub usage: Option<PathBuf>,
    /// Whether CAF serves its own tools: a relay was given.
    pub serves_tools: bool,
}

/// The shelf the debugger keeps its chats on.
pub const SHELF: &str = "debugger";

/// [`SHELF`], as CAF names it.
#[must_use]
pub fn shelf() -> Shelf {
    Shelf(SHELF.to_owned())
}

/// The host the debugger is to CAF: it shows permission questions and
/// thinking, but no forms or links, and starts an adapter for each chat,
/// so chats with the fake agent, whose script serves one session, don't
/// share one.
#[must_use]
pub fn host() -> Host {
    let mut host = Host::new("caf-debugger", env!("CARGO_PKG_VERSION"));
    host.shows.permission_questions = true;
    host.shows.thinking = true;
    host.shows.forms = false;
    host.shows.links = false;
    host.grouping = Grouping::PerChat;
    host
}

/// The debugger's own tool, an example of an app's: it counts the words
/// in a text. Every chat given CAF's tools is given it too.
pub const WORD_COUNT: &str = "word_count";

/// What [`WORD_COUNT`] is given.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct Count {
    /// The text to count the words of.
    text: String,
}

/// The debugger's own tools: [`word_count`].
#[must_use]
pub fn app_tools() -> AppTools {
    AppTools::new()
        .with(word_count())
        .expect("word_count is a tool CAF takes")
}

/// [`WORD_COUNT`], read-only: it answers how many runs of characters
/// between spaces its text has.
pub fn word_count() -> impl AppTool {
    tool(WORD_COUNT, |_call, input: Count| async move {
        Done::answer(match input.text.split_whitespace().count() {
            1 => "1 word".to_owned(),
            words => format!("{words} words"),
        })
    })
    .title(|input: &Count| match input.text.chars().count() {
        1 => "Count the words in 1 character".to_owned(),
        characters => format!("Count the words in {characters} characters"),
    })
    .called("Count words")
    .describe("Counts the words in a text: the runs of characters between spaces.")
    .read_only()
}

/// The debugger's example skill, an example of an app's: it summarises a
/// file or some text, in the house style of a file beside it, and counts
/// the summary's words with [`WORD_COUNT`]. Every chat given CAF's tools
/// is given it too.
pub const SUMMARISE: &str = "summarise";

/// The debugger's own skills: [`SUMMARISE`], built into it. It reads no
/// skills from disk, not the user's nor a project's, so it trusts nothing.
#[must_use]
pub fn skills() -> Skills {
    Skills::new().embedded(
        EmbeddedSkill::new(SUMMARISE)
            .text("SKILL.md", include_str!("../skills/summarise/SKILL.md"))
            .text("style.md", include_str!("../skills/summarise/style.md")),
    )
}

/// What viewers may do: open a chat with any of `agents` in any absolute
/// folder, with no MCP servers, and, if CAF's tools are `served`, those
/// of them the viewer asks for (its open-chat form's "CAF's tools", on
/// unless unticked) with [`WORD_COUNT`] and the debugger's [`skills`] if
/// it asks for any, act on every chat, install agents and sign in and out
/// of them, and read usage and set prices. No chat trusts its project. If
/// chats are `saved`, each opened is kept on [`SHELF`], and viewers may
/// restore those kept there, with no MCP servers, and, if they're served,
/// all of CAF's tools, [`WORD_COUNT`] and the skills, unless `untooled`
/// notes it was opened without them: what a chat was given isn't saved.
/// Where they aren't served, chats are given none, which CAF would
/// refuse. A chat without CAF's tools has no skills either.
#[must_use]
pub fn rules(
    agents: &[AgentSpec],
    saved: bool,
    served: bool,
    untooled: Arc<Untooled>,
) -> ViewerRules {
    let names: Vec<_> = agents.iter().map(|agent| agent.name.clone()).collect();
    let mut rules = ViewerRules::default();
    rules.agents = true;
    rules.usage = true;
    rules.open = Box::new(move |request| {
        if !names.contains(&request.agent) || !request.cwd.is_absolute() {
            return None;
        }
        let mut open = OpenChat::new(request.agent.0.clone(), request.cwd.clone());
        open.session = request.session.clone();
        open.shelf = saved.then(shelf);
        // CAF's tools the viewer asks for, and word_count and the skills
        // with them: never the app's tools or skills it names, which are
        // the debugger's to give.
        open.tools = Tools::none().with_skills(SkillChoice::None);
        if served && !request.tools.caf.is_empty() {
            open.tools = Tools::caf(request.tools.caf.iter().copied()).and_app([WORD_COUNT]);
        }
        Some(open)
    });
    if saved {
        rules.restore = Box::new(move |chat, on| {
            let tools = if served && !untooled.has(chat) {
                Tools::caf(CafTool::ALL).and_app([WORD_COUNT])
            } else {
                Tools::none().with_skills(SkillChoice::None)
            };
            (on.0 == SHELF).then(|| RestoreChat::new(chat, shelf()).with_tools(tools))
        });
    }
    rules
}

/// The debugger's chats opened without CAF's tools, noted so a restored
/// one is given none again: what a chat was given isn't in its save, and
/// a restore is decided before the chat is read.
///
/// - **Noted as it happens:** CAF's steps are tapped as CAF takes them
///   ([`Untooled::step`]), so a chat is noted before anything can restore
///   it. A deleted chat is forgotten, and so is any chat that was in the
///   note as this debugger started that the store's first listing doesn't
///   have, deleted while no debugger was running: never one noted since,
///   by this debugger or another sharing the store, which a listing may
///   not have yet.
/// - **Kept in a file of the debugger's own** in the store's folder,
///   [`UNTOOLED_FILE`]: a JSON list of chat ids, its user's alone. A
///   thread of its own writes it, never CAF's, reading it again before
///   each write, so another debugger's notes in the same store are kept,
///   and writing it whole, renamed into place. It's done once this is
///   dropped. Without a store, it's kept in memory only.
/// - **A note that's missing or can't be read** notes none, so every
///   chat is restored with CAF's tools, the default.
#[derive(Debug, Default)]
pub struct Untooled {
    chats: Mutex<BTreeSet<ChatId>>,
    /// The chats noted since this debugger started: never pruned.
    noted: Mutex<BTreeSet<ChatId>>,
    /// The chats in the note as this debugger started: the only ones the
    /// first listing may prune.
    at_start: BTreeSet<ChatId>,
    /// Whether the store's first listing has been seen.
    listed: AtomicBool,
    /// The thread writing the file, and what it's to write, if there's a
    /// file.
    writer: Mutex<Option<(std::sync::mpsc::Sender<Change>, std::thread::JoinHandle<()>)>>,
}

/// A change to [`Untooled`]'s notes.
#[derive(Debug)]
enum Change {
    /// A chat opened without CAF's tools.
    Add(ChatId),
    /// A chat deleted.
    Remove(ChatId),
    /// These chats are no longer in the store.
    Prune(BTreeSet<ChatId>),
}

impl Change {
    fn apply(&self, chats: &mut BTreeSet<ChatId>) {
        match self {
            Self::Add(chat) => {
                chats.insert(*chat);
            }
            Self::Remove(chat) => {
                chats.remove(chat);
            }
            Self::Prune(gone) => chats.retain(|chat| !gone.contains(chat)),
        }
    }
}

/// The file [`Untooled`] is kept in, in the store's folder: the store
/// keeps each shelf in a folder of its own, and never reads its root's
/// files.
pub const UNTOOLED_FILE: &str = "caf-debugger-untooled.json";

impl Untooled {
    /// What's noted in the store at `store`, or nothing if there's no
    /// note yet, with a thread to write its changes.
    #[must_use]
    pub fn in_store(store: &Path) -> Self {
        let file = store.join(UNTOOLED_FILE);
        let chats = read_untooled(&file);
        let (changes, coming) = std::sync::mpsc::channel::<Change>();
        let writer = std::thread::spawn(move || {
            while let Ok(change) = coming.recv() {
                let mut chats = read_untooled(&file);
                change.apply(&mut chats);
                let partial = file.with_extension(format!("json.{}", std::process::id()));
                let written = serde_json::to_vec(&chats)
                    .map_err(std::io::Error::other)
                    .and_then(|bytes| write_private(&partial, &bytes))
                    .and_then(|()| std::fs::rename(&partial, &file));
                if let Err(error) = written {
                    log::warn!(
                        "{} can't be written, so a restored chat may be given CAF's tools: {error}",
                        file.display()
                    );
                }
            }
        });
        Self {
            at_start: chats.clone(),
            chats: Mutex::new(chats),
            noted: Mutex::new(BTreeSet::new()),
            listed: AtomicBool::new(false),
            writer: Mutex::new(Some((changes, writer))),
        }
    }

    /// Whether `chat` was opened without CAF's tools.
    #[must_use]
    pub fn has(&self, chat: ChatId) -> bool {
        self.chats.lock().is_ok_and(|chats| chats.contains(&chat))
    }

    /// Notes what a step of CAF's says: a chat opened without CAF's
    /// tools, a chat deleted, or the store's first listing. Quick: on
    /// CAF's task, it only changes what's in memory, and hands the file's
    /// change to its thread.
    pub fn step(&self, event: &Event<NoAppItems>) {
        let change = match event {
            Event::Host(HostCommand::OpenChat { chat, open }) if open.tools.is_empty() => {
                if let Ok(mut noted) = self.noted.lock() {
                    noted.insert(*chat);
                }
                Change::Add(*chat)
            }
            Event::Host(HostCommand::Delete { chat, .. }) => Change::Remove(*chat),
            Event::Storage {
                event:
                    StorageEvent::Listed {
                        chats, unreadable, ..
                    },
                ..
            } if !self.listed.swap(true, Ordering::Relaxed) => {
                let noted = self
                    .noted
                    .lock()
                    .map(|noted| noted.clone())
                    .unwrap_or_default();
                let there: BTreeSet<ChatId> = (chats.iter().map(|header| header.chat))
                    .chain(unreadable.iter().map(|(chat, _)| *chat))
                    .collect();
                Change::Prune(
                    (self.at_start.iter())
                        .filter(|chat| !there.contains(chat) && !noted.contains(chat))
                        .copied()
                        .collect(),
                )
            }
            _ => return,
        };
        if let Ok(mut chats) = self.chats.lock() {
            change.apply(&mut chats);
        }
        if let Ok(writer) = self.writer.lock()
            && let Some((changes, _)) = writer.as_ref()
        {
            let _ = changes.send(change);
        }
    }
}

impl Drop for Untooled {
    /// Waits for the file's last write.
    fn drop(&mut self) {
        let writer = self.writer.get_mut().ok().and_then(Option::take);
        if let Some((changes, writer)) = writer {
            drop(changes);
            let _ = writer.join();
        }
    }
}

/// The chats noted in `file`: none if there's none, or it can't be read,
/// which is warned of.
fn read_untooled(file: &Path) -> BTreeSet<ChatId> {
    let read = std::fs::read(file).and_then(|bytes| {
        serde_json::from_slice(&bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    });
    match read {
        Ok(chats) => chats,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => {
            log::warn!(
                "{} can't be read, so it notes no chat: {error}",
                file.display()
            );
            BTreeSet::new()
        }
    }
}

/// Writes `bytes` to a file at `path` that only its user may read or
/// write, made so, or emptied and made so if it's there.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Starts CAF with `agents`, recording to `record` if given, keeping chats
/// in a file store in `store` if given, and usage in the ledger `usage`
/// says if given, serving CAF's tools as `tools` says, with the
/// debugger's own ([`app_tools`]) and its [`skills`] beside them, and checking every
/// step against replays of it. With a store, [`SHELF`] is listed at once. Must be called on a tokio runtime.
#[must_use]
pub fn start(
    agents: Vec<AgentSpec>,
    record: Option<PathBuf>,
    store: Option<PathBuf>,
    usage: Option<UsageConfig>,
    mut tools: ToolsConfig,
) -> Live {
    let base = Base {
        host: host(),
        agents: agents.clone(),
    };
    let served = !matches!(tools.relay, Relay::None);
    if served {
        tools.app = app_tools();
    }
    let untooled = Arc::new(match &store {
        Some(store) => Untooled::in_store(store),
        None => Untooled::default(),
    });
    let rules = Arc::new(rules(
        &agents,
        store.is_some(),
        served,
        Arc::clone(&untooled),
    ));
    let mut config = Config::new(base.host.clone(), agents);
    config.record.clone_from(&record);
    config.store = (store.as_ref()).map(|root| Box::new(FileStore::new(root)) as Box<dyn Store>);
    let ledger = (usage.as_ref()).map(|usage| usage.folder.clone());
    config.usage = usage;
    config.tools = tools;
    if served {
        config.skills = skills();
    }
    let (tap, steps) = mpsc::unbounded_channel();
    let tap = Tap {
        steps: tap,
        untooled: Arc::clone(&untooled),
    };
    let (caf, running) = Caf::start_watching(config, tap);
    if store.is_some() {
        let listing = caf.clone();
        tokio::spawn(async move {
            if let Err(error) = listing.list_saved(shelf()).await {
                log::warn!("the saved chats can't be listed: {error}");
            }
        });
    }
    // The kit makes the file as CAF starts, or says why it couldn't. The
    // name was free, and has the process's id in it, so a file there now
    // is this run's.
    let recording = record.filter(|path| {
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
    });
    let file = recording.as_ref().map(|path| path.display().to_string());
    let run = Some(caf.run().to_owned());
    let book = Arc::new(Book::new(Mode::Live, file, run, base));
    let checking = Arc::clone(&book);
    // On a thread of its own, so checking never slows CAF's tasks.
    std::thread::spawn(move || check(&checking, steps));
    Live {
        caf,
        running,
        book,
        rules,
        recording,
        store,
        usage: ledger,
        serves_tools: served,
    }
}

/// A step, as CAF's task hands it on.
struct Raw {
    now: Now,
    event: Box<RawValue>,
    directives: Box<RawValue>,
    /// Its line in the recording, if it went into one.
    line: Option<String>,
}

/// Takes each step on CAF's task: it writes the event and directives as
/// JSON, which is all the time it takes there, and hands them on.
struct Tap {
    steps: mpsc::UnboundedSender<Raw>,
    /// Noted at once, so a chat is noted before it can be restored.
    untooled: Arc<Untooled>,
}

impl Steps<NoAppItems> for Tap {
    fn step(&mut self, step: CafStep<'_, NoAppItems>) {
        self.untooled.step(step.event);
        // An event that won't write is left as `null`, which won't read
        // back, so the check reports it.
        let event = serde_json::value::to_raw_value(step.event).unwrap_or_else(|error| {
            log::error!("a step's event didn't write as JSON: {error}");
            RawValue::NULL.to_owned()
        });
        let raw = Raw {
            now: step.now,
            event,
            directives: to_json(step.directives),
            line: step.line.map(str::to_owned),
        };
        // Once the checker has gone, so has the debugger.
        let _ = self.steps.send(raw);
    }
}

/// Checks every step, adds it to the book, and keeps the book's copies of
/// the core, until CAF's task ends.
///
/// Two cores replay CAF's events, and each must give out what CAF's own
/// gave out ([`Check`]):
/// - one is given the steps' own events. Its copies are the book's
///   checkpoints, so after it diverges it carries on, unchecked;
/// - one is given the recording's lines, while CAF records. A step with
///   no line means the recording has stopped, and so does this check.
fn check(book: &Book, mut steps: mpsc::UnboundedReceiver<Raw>) {
    let mut replay = book.base.core();
    let mut checking = true;
    // Made as the first step comes, if it has a line. Its agents are as
    // given: a recording's header leaves out their arguments and the
    // values of their variables, which only `Start`'s command holds, so a
    // core made from the header differs from this one there alone.
    let mut recording: Option<Core> = None;
    let mut first = true;
    let mut no = 0;
    while let Some(raw) = steps.blocking_recv() {
        no += 1;
        let diverged = check_steps(&mut replay, no, &raw);
        if first && raw.line.is_some() {
            recording = Some(book.base.core());
        }
        first = false;
        let mut recording_diverged = None;
        if let Some(core) = &mut recording {
            match &raw.line {
                Some(line) => {
                    recording_diverged = check_recording(core, no, &raw, line);
                    book.recording_checked_one();
                }
                None => {
                    log::info!("the recording has stopped, and so has the check of it");
                    recording = None;
                }
            }
        }
        book.checkpoint(no, &replay);
        book.add([Step {
            no,
            now: raw.now,
            event: shown_event(raw.event),
            directives: shown_directives(raw.directives),
        }]);
        if let Some(diverged) = diverged.filter(|_| checking) {
            book.diverged_at(diverged);
            checking = false;
        }
        if let Some(diverged) = recording_diverged {
            book.diverged_at(diverged);
            recording = None;
        }
    }
    book.complete();
}

/// Gives the steps' replay core a step, and says how it diverged, if it
/// did.
fn check_steps(core: &mut Core, no: u64, raw: &Raw) -> Option<Diverged> {
    let got = take(core, raw.now, &raw.event)
        .ok()
        .map(|out| to_json(&out));
    let same = got.as_ref().is_some_and(|got| {
        json(&raw.directives).is_some_and(|expected| json(got) == Some(expected))
    });
    (!same).then(|| Diverged {
        check: Check::Steps,
        at: no,
        expected: raw.directives.clone(),
        got,
    })
}

/// Gives the recording's replay core a step's line, and says how it
/// diverged, if it did: but for what the recording hides ([`hidden`]).
fn check_recording(core: &mut Core, no: u64, raw: &Raw, line: &str) -> Option<Diverged> {
    #[derive(serde::Deserialize)]
    struct Line {
        now: Now,
        event: Box<RawValue>,
    }
    let got = (serde_json::from_str::<Line>(line).ok())
        .and_then(|line| take(core, line.now, &line.event).ok())
        .map(|out| to_json(&out));
    let same = got.as_ref().is_some_and(|got| {
        let expected = json(&raw.directives).map(|mut all| {
            hidden(&mut all);
            all
        });
        let got = json(got).map(|mut all| {
            hidden(&mut all);
            all
        });
        expected.is_some() && expected == got
    });
    (!same).then(|| Diverged {
        check: Check::Recording,
        at: no,
        expected: raw.directives.clone(),
        got,
    })
}

/// A step's event as the book shows it: [`Serving`]'s key, which makes
/// every chat's relay token, is `[hidden]`, as in a recording.
///
/// [`Serving`]: caf_core::event::Serving
fn shown_event(event: Box<RawValue>) -> Box<RawValue> {
    let Some(mut value) = json(&event).filter(|value| value["type"] == "Serving") else {
        return event;
    };
    value["value"]["key"] = HIDDEN_KEY.into();
    serde_json::value::to_raw_value(&value).unwrap_or(event)
}

/// A step's directives as the book shows them: each relay's token, in the
/// `mcpServers` of a message that opens, loads or resumes a session, is
/// `[hidden]`. Its `bytes` stay bytes.
fn shown_directives(directives: Box<RawValue>) -> Box<RawValue> {
    // The messages are bytes, so only a write's are looked into.
    if !directives.get().contains(r#""Write""#) {
        return directives;
    }
    let Some(mut all) = json(&directives) else {
        return directives;
    };
    let mut changed = false;
    for directive in all.as_array_mut().into_iter().flatten() {
        if directive["type"] != "Agent" || directive["value"]["type"] != "Write" {
            continue;
        }
        let bytes = &mut directive["value"]["value"]["bytes"];
        let Some(raw) = serde_json::from_value::<Vec<u8>>(bytes.clone()).ok() else {
            continue;
        };
        let Ok(mut message) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            continue;
        };
        let mut hid = false;
        for server in message["params"]["mcpServers"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            for pair in server["env"].as_array_mut().into_iter().flatten() {
                if pair["name"] == caf_relay::TOKEN_VAR {
                    pair["value"] = HIDDEN_KEY.into();
                    hid = true;
                }
            }
        }
        if hid {
            let mut written = serde_json::to_vec(&message).unwrap_or_default();
            if raw.ends_with(b"\n") {
                written.push(b'\n');
            }
            *bytes = written.into();
            changed = true;
        }
    }
    if !changed {
        return directives;
    }
    serde_json::value::to_raw_value(&all).unwrap_or(directives)
}

/// What the book shows for a secret, as a recording does.
const HIDDEN_KEY: &str = caf_core::mcp::HIDDEN;

/// Raw JSON, read.
fn json(raw: &RawValue) -> Option<serde_json::Value> {
    serde_json::from_str(raw.get()).ok()
}

/// Directives with what a recording hides taken out, so a replay of the
/// recording and the live run can be compared:
/// - A recording hides the values of MCP servers' variables and headers
///   in the host's event that opens or restores a chat, and those reach
///   the agent in the `mcpServers` of the message that opens, resumes or
///   loads its session: so
///   in each `Write` to an agent whose message has `params.mcpServers`,
///   every server's `env` and `headers` values become `null`. Its `bytes`
///   are compared as the JSON they hold; every other `Write`'s bytes stay
///   as they are.
/// - A recording hides what the user pasted into a sign-in, a one-time
///   code, which a replay reads as empty: so each `Setup` `Paste`'s
///   `text` becomes `null`.
///
/// - A recording hides [`Serving`]'s key, which a replay reads as zeros,
///   so each relay's token differs: it's in an MCP server's `env`, which
///   the first rule already takes out.
///
/// Nothing else a recording hides changes a directive:
/// - of an agent's sign-in status, it keeps only the kind, which is all
///   the core reads;
/// - agents' arguments and variables, left out of the header, reach
///   only `Start`, and the check's core is made with them as given.
///
/// [`Serving`]: caf_core::event::Serving
fn hidden(directives: &mut serde_json::Value) {
    let Some(all) = directives.as_array_mut() else {
        return;
    };
    for directive in all {
        if directive["type"] == "Setup" && directive["value"]["type"] == "Paste" {
            directive["value"]["value"]["text"] = serde_json::Value::Null;
            continue;
        }
        if directive["type"] != "Agent" || directive["value"]["type"] != "Write" {
            continue;
        }
        let bytes = &mut directive["value"]["value"]["bytes"];
        let Some(mut message) = (serde_json::from_value::<Vec<u8>>(bytes.clone()).ok())
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        else {
            continue;
        };
        let Some(servers) = message["params"]["mcpServers"].as_array_mut() else {
            continue;
        };
        for server in servers {
            for list in ["env", "headers"] {
                for pair in server[list].as_array_mut().into_iter().flatten() {
                    pair["value"] = serde_json::Value::Null;
                }
            }
        }
        *bytes = message;
    }
}

#[cfg(test)]
mod tests {
    use caf_core::agent::{AgentSpec, SpawnCommand};
    use caf_core::profiles::{Builtin, ProfileChoice};
    use caf_core::time::{Mono, Now, Wall};
    use caf_core::viewer::OpenRequest;
    use serde_json::json;
    use serde_json::value::RawValue;

    use std::path::Path;
    use std::sync::Arc;

    use caf_core::skill::{SkillLoad, SkillSource};

    use super::{
        CafTool, Raw, SUMMARISE, Shelf, SkillChoice, Tools, UNTOOLED_FILE, Untooled, WORD_COUNT,
        app_tools, check_recording, check_steps, hidden, host, rules, shelf, shown_directives,
        shown_event, skills, word_count,
    };
    use crate::inspector::Check;
    use crate::replay::{Base, take, to_json};

    fn agents() -> Vec<AgentSpec> {
        vec![AgentSpec::command(
            "fake",
            SpawnCommand::new("/bin/true"),
            ProfileChoice::Builtin(Builtin::Fake),
        )]
    }

    fn raw(event: &serde_json::Value, directives: Box<RawValue>) -> Raw {
        Raw {
            now: Now {
                wall: Wall(1000),
                mono: Mono(1000),
            },
            event: serde_json::value::to_raw_value(event).unwrap(),
            directives,
            line: None,
        }
    }

    fn untooled() -> Arc<Untooled> {
        Arc::new(Untooled::default())
    }

    fn base() -> Base {
        Base {
            host: host(),
            agents: agents(),
        }
    }

    /// The host's event opening a chat in `cwd`.
    fn open(cwd: &str) -> serde_json::Value {
        json!({"type": "Host", "value": {"type": "OpenChat", "value": {
            "chat": 1, "open": {"agent": "fake", "cwd": cwd, "session": {"type": "New"}, "mcp_servers": []},
        }}})
    }

    /// What a core gives out for `event`, as CAF's would.
    fn out(event: &serde_json::Value) -> Box<RawValue> {
        let step = raw(event, to_json(&[]));
        to_json(&take(&mut base().core(), step.now, &step.event).expect("it reads"))
    }

    #[test]
    fn the_steps_check_finds_directives_that_differ_and_events_that_dont_read() {
        let open = open("/work");
        let out = out(&open);
        assert_ne!(out.get(), "[]");
        assert!(check_steps(&mut base().core(), 1, &raw(&open, out.clone())).is_none());

        let diverged =
            check_steps(&mut base().core(), 7, &raw(&open, to_json(&[]))).expect("it differs");
        assert_eq!((diverged.check, diverged.at), (Check::Steps, 7));
        assert_eq!(diverged.expected.get(), "[]");
        assert_eq!(
            diverged.got.map(|got| got.get().to_owned()),
            Some(out.get().to_owned())
        );

        let unreadable = raw(&json!({"type": "Nonsense"}), to_json(&[]));
        let diverged = check_steps(&mut base().core(), 2, &unreadable).expect("it differs");
        assert!(diverged.got.is_none());
    }

    #[test]
    fn the_recording_check_replays_the_line_and_finds_what_differs() {
        let live = open("/work");
        let raw = raw(&live, out(&live));
        let line = |event: &serde_json::Value| {
            json!({"now": {"wall": 1000, "mono": 1000}, "event": event}).to_string()
        };
        assert!(check_recording(&mut base().core(), 1, &raw, &line(&live)).is_none());
        // A line that replays otherwise: here, opening with an agent
        // there isn't, which the core refuses.
        let mut other = live.clone();
        other["value"]["value"]["open"]["agent"] = json!("nobody");
        let diverged =
            check_recording(&mut base().core(), 3, &raw, &line(&other)).expect("it differs");
        assert_eq!((diverged.check, diverged.at), (Check::Recording, 3));
        assert!(diverged.got.is_some());
        let diverged =
            check_recording(&mut base().core(), 3, &raw, "not a line").expect("it differs");
        assert!(diverged.got.is_none());
    }

    /// A `Write` of `message` to process 3.
    fn write(message: &serde_json::Value) -> serde_json::Value {
        let bytes = serde_json::to_vec(message).unwrap();
        json!({"type": "Agent", "value": {"type": "Write", "value": {"process": 3, "bytes": bytes}}})
    }

    #[test]
    fn only_mcp_servers_values_are_hidden_from_the_recording_check() {
        let session = |env: &str, header: &str, name: &str| {
            write(
                &json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": "/w", "mcpServers": [
                    {"name": name, "command": "/bin/gh", "args": [], "env": [{"name": "TOKEN", "value": env}]},
                    {"type": "http", "name": "maps", "url": "http://x", "headers": [{"name": "Authorization", "value": header}]},
                ]}}),
            )
        };
        let compared = |directive: serde_json::Value| {
            let mut all = json!([directive]);
            hidden(&mut all);
            all
        };
        // The values alone may differ.
        assert_eq!(
            compared(session("s3cret", "Bearer s3cret", "gh")),
            compared(session("[redacted]", "[redacted]", "gh"))
        );
        // Not a name, nor anything else.
        assert_ne!(
            compared(session("s3cret", "Bearer s3cret", "gh")),
            compared(session("[redacted]", "[redacted]", "github"))
        );
        let prompt = |text: &str| {
            write(
                &json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"prompt": [{"type": "text", "text": text}]}}),
            )
        };
        assert_ne!(compared(prompt("a")), compared(prompt("b")));
        // Another write's bytes stay bytes, compared exactly.
        assert_eq!(compared(prompt("a")), json!([prompt("a")]));
    }

    #[test]
    fn only_a_pasted_codes_text_is_hidden_from_the_recording_check() {
        let paste = |ticket: u64, text: &str| json!({"type": "Setup", "value": {"type": "Paste", "value": {"ticket": ticket, "text": text}}});
        let compared = |directive: serde_json::Value| {
            let mut all = json!([directive]);
            hidden(&mut all);
            all
        };
        // As the live run gave it, and as a replay of the recording does.
        assert_eq!(
            compared(paste(1005, "code#state")),
            compared(paste(1005, ""))
        );
        assert_ne!(
            compared(paste(1005, "code#state")),
            compared(paste(1006, ""))
        );
        // Nothing else of the setup driver's.
        let sign_in = |url: &str| json!({"type": "Setup", "value": {"type": "Run", "value": {"ticket": 1005, "url": url}}});
        assert_ne!(compared(sign_in("a")), compared(sign_in("b")));
    }

    #[test]
    fn viewers_may_install_agents_and_sign_in_and_out() {
        assert!(rules(&agents(), false, true, untooled()).agents);
    }

    #[test]
    fn viewers_may_read_usage_and_set_prices() {
        assert!(rules(&agents(), false, true, untooled()).usage);
    }

    #[test]
    fn a_viewer_naming_the_apps_tools_gets_only_word_count_and_only_with_cafs() {
        let untooled = untooled();
        let rules = rules(&agents(), false, true, Arc::clone(&untooled));
        let request = OpenRequest::new("fake", "/home/me/project");
        let named = request
            .clone()
            .with_tools(Tools::caf([CafTool::Read]).and_app(["rm_rf", WORD_COUNT]));
        assert_eq!(
            (rules.open)(&named).expect("allowed").tools,
            Tools::caf([CafTool::Read]).and_app([WORD_COUNT])
        );
        // Asking for the app's tools alone is asking for none.
        let alone = request.with_tools(Tools::none().and_app([WORD_COUNT]));
        let open = (rules.open)(&alone).expect("allowed");
        assert!(open.tools.is_empty(), "{:?}", open.tools);
        let chat = caf_core::ChatId::from_number(7);
        untooled.step(&caf_core::event::Event::Host(
            caf_core::event::HostCommand::OpenChat { chat, open },
        ));
        assert!(untooled.has(chat), "noted as opened without tools");
    }

    #[test]
    fn viewers_may_open_the_agents_on_offer_in_absolute_folders_with_cafs_tools_and_word_count() {
        let rules = rules(&agents(), false, true, untooled());
        let open = rules.open.as_ref();
        let mut request = OpenRequest::new("fake", "/home/me/project");
        let chat = open(&request).expect("allowed");
        assert_eq!(chat.agent.0, "fake");
        assert!(chat.mcp_servers.is_empty());
        assert!(chat.tools.is_empty(), "none asked for");
        let all = Tools::caf(CafTool::ALL);
        let asked = request.clone().with_tools(all.clone());
        assert_eq!(
            open(&asked).expect("allowed").tools,
            all.and_app([WORD_COUNT])
        );
        let some = Tools::caf([CafTool::Read]);
        let asked = request.clone().with_tools(some.clone());
        assert_eq!(
            open(&asked).expect("allowed").tools,
            some.and_app([WORD_COUNT])
        );
        request.cwd = "project".into();
        assert!(open(&request).is_none(), "a relative folder");
        assert!(
            open(&OpenRequest::new("claude", "/home/me")).is_none(),
            "not on offer"
        );
    }

    /// A step's event, from its JSON.
    fn event(value: serde_json::Value) -> caf_core::event::Event {
        serde_json::from_value(value).expect("an event")
    }

    /// The host opening `chat` with these `tools`, or with none said, as
    /// recordings from before tools were.
    fn opened(chat: caf_core::ChatId, tools: Option<serde_json::Value>) -> caf_core::event::Event {
        let mut open =
            json!({"agent": "fake", "cwd": "/w", "session": {"type": "New"}, "mcp_servers": []});
        if let Some(tools) = tools {
            open["tools"] = tools;
        }
        event(
            json!({"type": "Host", "value": {"type": "OpenChat", "value": {"chat": chat, "open": open}}}),
        )
    }

    /// The store's listing of these chats, by their headers, with
    /// `unreadable` apart.
    fn listed(
        chats: &[caf_core::ChatId],
        unreadable: &[caf_core::ChatId],
    ) -> caf_core::event::Event {
        let header = |chat: &caf_core::ChatId| {
            json!({
                "chat": chat, "agent": "fake", "profile": null, "cwd": "/w", "made": 1, "changed": 1,
                "label": null, "first": null, "turns": 0, "closed": false, "archived": null,
            })
        };
        let unreadable: Vec<_> = (unreadable.iter())
            .map(|chat| json!([chat, {"type": "Damaged", "value": "torn"}]))
            .collect();
        event(
            json!({"type": "Storage", "value": {"ticket": 1, "event": {"type": "Listed", "value": {
                "chats": chats.iter().map(header).collect::<Vec<_>>(), "unreadable": unreadable,
            }}}}),
        )
    }

    #[test]
    fn a_chat_opened_without_cafs_tools_is_restored_without_them_by_the_next_debugger() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("caf-untooled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let chat = caf_core::ChatId::from_number;
        let (bare, tooled, older, gone) = (chat(1), chat(2), chat(3), chat(4));
        {
            let untooled = Untooled::in_store(&dir);
            untooled.step(&opened(bare, Some(json!({"caf": []}))));
            untooled.step(&opened(tooled, Some(json!({"caf": [{"type": "Read"}]}))));
            untooled.step(&opened(older, None));
            untooled.step(&opened(gone, None));
            // Noted at once, before the file's written.
            assert!(untooled.has(bare) && untooled.has(older) && !untooled.has(tooled));
            let deleted = event(
                json!({"type": "Host", "value": {"type": "Delete", "value": {"chat": gone, "shelf": "debugger"}}}),
            );
            untooled.step(&deleted);
            assert!(!untooled.has(gone));
            // Dropped: its writes are done.
        }
        let file = dir.join(UNTOOLED_FILE);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the user's alone");

        // The next debugger reads the note back, and restores so.
        // A chat deleted while no debugger ran, still in the note.
        let stale = chat(6);
        let noted: Vec<caf_core::ChatId> =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::write(
            &file,
            serde_json::to_vec(&[noted, vec![stale]].concat()).unwrap(),
        )
        .unwrap();
        let next = Arc::new(Untooled::in_store(&dir));
        assert!(next.has(bare) && next.has(older) && next.has(stale));
        assert!(!next.has(tooled) && !next.has(gone));
        let restoring = rules(&agents(), true, true, Arc::clone(&next));
        assert!(
            (restoring.restore)(bare, &shelf())
                .unwrap()
                .tools
                .is_empty()
        );
        assert_eq!(
            (restoring.restore)(tooled, &shelf()).unwrap().tools,
            Tools::caf(CafTool::ALL).and_app([WORD_COUNT])
        );

        // Another debugger, sharing the store, notes a chat after this one
        // started: the next write reads the file again, and keeps it.
        let other = chat(5);
        std::fs::write(
            &file,
            serde_json::to_vec(&[bare, older, stale, other]).unwrap(),
        )
        .unwrap();
        // The first listing prunes only what was in the note as this
        // debugger started and the store no longer has: not an unreadable
        // chat, nor one noted since, by this debugger or the other, which
        // the listing doesn't have yet. A later listing changes nothing.
        let fresh = chat(7);
        next.step(&opened(fresh, None));
        next.step(&listed(&[bare], &[older]));
        assert!(next.has(fresh), "noted since it started: never pruned");
        assert!(!next.has(stale), "in the note at start, and gone: pruned");
        next.step(&listed(&[], &[]));
        assert!(next.has(bare) && next.has(older));
        drop(restoring);
        let next = Arc::into_inner(next).expect("the only one");
        drop(next);
        let kept = Untooled::in_store(&dir);
        assert!(kept.has(bare) && kept.has(older));
        assert!(
            kept.has(other),
            "another debugger's fresh note: kept, though unlisted"
        );
        assert!(!kept.has(stale), "deleted while no debugger ran: pruned");
        assert!(
            kept.has(fresh),
            "noted since it started: kept in the file too"
        );

        // No note, or one that can't be read, notes none: all tools.
        assert!(!Untooled::in_store(&dir.join("elsewhere")).has(bare));
        std::fs::write(&file, "not json").unwrap();
        let unread = Arc::new(Untooled::in_store(&dir));
        assert!(!unread.has(bare));
        let restoring = rules(&agents(), true, true, unread);
        assert_eq!(
            (restoring.restore)(bare, &shelf()).unwrap().tools,
            Tools::caf(CafTool::ALL).and_app([WORD_COUNT])
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn word_count_counts_the_words_only_reading() {
        let tools = app_tools();
        let [spec] = tools.specs().try_into().unwrap();
        assert_eq!(
            (spec.name.as_str(), spec.title.as_str()),
            (WORD_COUNT, "Count words")
        );
        assert!(spec.hints.read_only && !spec.hints.destructive && !spec.hints.open_world);
        let tool = word_count();
        let count = |text: &str| {
            caf_driver_tokio::try_tool(&tool, serde_json::json!({ "text": text }), Path::new("/"))
        };
        let tried = count("one two  three\nfour").await;
        assert_eq!(tried.title, "Count the words in 19 characters");
        assert_eq!(tried.done.answer, caf_core::mcp::Answer::text("4 words"));
        assert_eq!(
            count("one").await.done.answer,
            caf_core::mcp::Answer::text("1 word")
        );
    }

    #[test]
    fn a_chat_given_cafs_tools_has_the_skills_and_one_without_them_has_none() {
        let untooled = untooled();
        let rules = rules(&agents(), true, true, Arc::clone(&untooled));
        let request = OpenRequest::new("fake", "/home/me/project");
        let asked = request.clone().with_tools(Tools::caf([CafTool::Read]));
        let open = (rules.open)(&asked).expect("allowed");
        assert_eq!(open.tools.skills, SkillChoice::All);
        assert!(!open.trust_project, "the debugger trusts no project");
        let bare = (rules.open)(&request).expect("allowed");
        assert_eq!(bare.tools.skills, SkillChoice::None);
        // A viewer can't choose them: they're the debugger's to give.
        let named = request.with_tools(Tools::none().with_skills(SkillChoice::only(["summarise"])));
        assert_eq!(
            (rules.open)(&named).expect("allowed").tools.skills,
            SkillChoice::None
        );
        let id = caf_core::ChatId::from_number(1000);
        assert_eq!(
            (rules.restore)(id, &shelf()).unwrap().tools.skills,
            SkillChoice::All
        );
        untooled.step(&caf_core::event::Event::Host(
            caf_core::event::HostCommand::OpenChat {
                chat: id,
                open: bare,
            },
        ));
        let restored = (rules.restore)(id, &shelf()).unwrap();
        assert_eq!(restored.tools.skills, SkillChoice::None);
        assert!(!restored.trust_project);
        let unserved = super::rules(&agents(), true, false, Arc::default());
        let asked = OpenRequest::new("fake", "/home/me").with_tools(Tools::caf(CafTool::ALL));
        assert_eq!(
            (unserved.open)(&asked).unwrap().tools.skills,
            SkillChoice::None
        );
    }

    #[tokio::test]
    async fn the_example_skill_can_be_used_and_loads_with_its_house_style_beside_it() {
        let skills = skills();
        let cwd = Path::new("/home/me/project");
        let found = caf_driver_tokio::try_skills(&skills, cwd, false).await;
        let [summarise] = found.as_slice() else {
            panic!("one skill: {found:?}")
        };
        assert_eq!(summarise.name, SUMMARISE);
        assert_eq!(summarise.problem, None, "it can be used");
        assert_eq!(summarise.argument_hint.as_deref(), Some("[file or text]"));
        assert!(summarise.user_invocable && summarise.model_invocable);
        assert_eq!(summarise.source, SkillSource::Embedded);
        let loaded = caf_driver_tokio::load_skill(&skills, cwd, false, SUMMARISE, "notes.md").await;
        let SkillLoad::Loaded { text } = loaded else {
            panic!("loaded: {loaded:?}")
        };
        assert!(
            text.starts_with("Base directory for this skill: "),
            "{text}"
        );
        assert!(text.contains("Summarise notes.md for someone"), "{text}");
        assert!(
            !text.contains("$ARGUMENTS") && !text.contains("${SKILL_DIR}"),
            "{text}"
        );
        let folder = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("Base directory for this skill: "))
            .expect("its folder");
        assert!(
            text.contains(&format!("{folder}/style.md")),
            "its house style, beside it: {text}"
        );
    }

    #[test]
    fn where_cafs_tools_arent_served_no_chat_is_given_them() {
        let rules = rules(&agents(), true, false, untooled());
        let asked = OpenRequest::new("fake", "/home/me").with_tools(Tools::caf(CafTool::ALL));
        assert!((rules.open)(&asked).expect("allowed").tools.is_empty());
        let id = caf_core::ChatId::from_number(1000);
        assert!(
            (rules.restore)(id, &shelf())
                .expect("allowed")
                .tools
                .is_empty()
        );
    }

    #[test]
    fn saved_chats_are_kept_on_the_debuggers_shelf_and_only_those_restored() {
        let rules = rules(&agents(), true, true, untooled());
        let chat = (rules.open)(&OpenRequest::new("fake", "/home/me/project")).expect("allowed");
        assert_eq!(chat.shelf, Some(shelf()));
        let id = caf_core::ChatId::from_number(1000);
        let restore = (rules.restore)(id, &shelf()).expect("allowed");
        assert_eq!((restore.chat, &restore.shelf), (id, &shelf()));
        assert!(restore.mcp_servers.is_empty(), "the servers new chats have");
        assert_eq!(
            restore.tools,
            Tools::caf(CafTool::ALL).and_app([WORD_COUNT]),
            "the form's default"
        );
        let elsewhere = Shelf("another app's".into());
        assert!((rules.restore)(id, &elsewhere).is_none());
        let unsaved = super::rules(&agents(), false, true, untooled());
        assert_eq!(
            (unsaved.open)(&OpenRequest::new("fake", "/home/me"))
                .unwrap()
                .shelf,
            None
        );
        assert!((unsaved.restore)(id, &shelf()).is_none());
    }

    #[test]
    fn the_book_shows_the_key_and_relay_tokens_hidden_and_the_rest_as_it_was() {
        let raw = |value: serde_json::Value| serde_json::value::to_raw_value(&value).unwrap();
        let read = |raw: &RawValue| serde_json::from_str::<serde_json::Value>(raw.get()).unwrap();
        let serving = json!({"type": "Serving", "value": {"socket": "/s", "key": "ab12"}});
        let shown = read(&shown_event(raw(serving)));
        assert_eq!(shown["value"], json!({"socket": "/s", "key": "[hidden]"}));
        let other = json!({"type": "Woken"});
        assert_eq!(read(&shown_event(raw(other.clone()))), other);

        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {"mcpServers": [
            {"name": "caf", "env": [{"name": "CAF_RELAY", "value": "/s"}, {"name": "CAF_RELAY_TOKEN", "value": "f00d"}]},
            {"name": "gh", "env": [{"name": "TOKEN", "value": "kept"}]},
        ]}});
        let mut bytes = serde_json::to_vec(&message).unwrap();
        bytes.push(b'\n');
        let directives = json!([
            {"type": "Agent", "value": {"type": "Write", "value": {"process": 1, "bytes": bytes}}},
            {"type": "Timer", "value": {"type": "WakeAt", "value": null}},
        ]);
        let shown = read(&shown_directives(raw(directives.clone())));
        let written: Vec<u8> =
            serde_json::from_value(shown[0]["value"]["value"]["bytes"].clone()).unwrap();
        assert_eq!(written.last(), Some(&b'\n'));
        let mut expected = message;
        expected["params"]["mcpServers"][0]["env"][1]["value"] = json!("[hidden]");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&written).unwrap(),
            expected
        );
        assert_eq!(shown[1], directives[1]);
    }
}
