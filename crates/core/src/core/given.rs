//! What a chat's agent session was given of the tools CAF serves it
//! ([`GivenTools`]), and telling the agent and the user when they've
//! changed since.
//!
//! An agent such as Claude Code keeps the tool definitions its session
//! began with for the session's life: opened again, it lists CAF's tools
//! afresh, but the model is still shown the old ones. So each time a
//! session is continued, the agent is told in its instructions which of
//! the tools it has changed since it began, with their definitions now,
//! and which are gone ([`tools_note`]); and the user is told, once a
//! change, what changed since the chat was last opened
//! ([`Note::ToolsChanged`]).
//!
//! The record is kept by each tool's fingerprint
//! ([`fingerprint`](crate::mcp::fingerprint)) of its definition as it's
//! listed ([`listing`](crate::mcp::listing)), the one function a chat's
//! connection lists its tools with, so what's compared is what the agent
//! is shown.

use serde_json::{Value, json};

use super::Core;
use crate::chat::{AppData, AppItem, Note};
use crate::ids::ChatId;
use crate::mcp::{AppListing, fingerprint, listing};
use crate::profiles::ProfileChoice;
use crate::time::Now;
use crate::tool::{CafTool, Fingerprint, GivenTool, GivenTools, ToolNamed};

/// The longest note to the agent of its tools having changed, in bytes:
/// 32 KiB, with an app's name of a usual length. Tools whose definitions
/// don't fit are named, each in a line.
pub(crate) const MOST_TOOLS_NOTE: usize = 32 << 10;

/// One tool a chat is served, as it's listed.
#[derive(Clone, Debug)]
pub(super) struct Listed {
    /// Its name, as it's served.
    pub(super) name: String,
    /// Its title, as the user reads it.
    pub(super) title: String,
    /// Its definition, as `tools/list` gives it.
    pub(super) definition: Value,
    /// Its definition's fingerprint.
    pub(super) print: Fingerprint,
}

impl Listed {
    /// The tool `definition` lists.
    fn of(definition: Value) -> Self {
        let text = |key: &str| (definition[key].as_str().unwrap_or_default()).to_owned();
        Self {
            name: text("name"),
            title: text("title"),
            print: fingerprint(&definition),
            definition,
        }
    }
}

impl<A: AppItem, D: AppData> Core<A, D> {
    /// The tools `chat` is served, in the order they're listed: CAF's own,
    /// then the app's.
    pub(super) fn served_listing(&self, chat: ChatId) -> Vec<Listed> {
        let Some(run) = self.runs.get(&chat) else {
            return Vec::new();
        };
        let app: Vec<AppListing> = (run.app_tools.iter())
            .filter_map(|name| self.app_spec(name))
            .map(AppListing::from)
            .collect();
        (listing(&run.caf_tools, &app).into_iter())
            .map(Listed::of)
            .collect()
    }

    /// What to tell `chat`'s agent, after CAF's own instructions, as its
    /// session is continued: [`tools_note`], if its profile says the agent
    /// keeps the definitions a session began with.
    pub(super) fn tools_note_for(&self, chat: ChatId, profile: &ProfileChoice) -> Option<String> {
        if !profile.keeps_tool_definitions() {
            return None;
        }
        let run = self.runs.get(&chat)?;
        tools_note(
            &self.host.name,
            run.given.as_ref(),
            &self.served_listing(chat),
            |name| profile.caf_tool_name(name),
        )
    }

    /// `chat`'s session opened at `now`: `continued` if it's the session
    /// its record is of, opened again, and otherwise a new one. A new
    /// one's record starts afresh, from what it's served. A continued
    /// one's gains the tools it's served for the first time, and the user
    /// is told of those served differently since it was last opened, or no
    /// longer: unless it isn't known what it was given, as of a chat saved
    /// by an older CAF, whose record just starts from now.
    pub(super) fn given_opened(&mut self, now: Now, chat: ChatId, continued: bool) {
        let listed = self.served_listing(chat);
        let Some(run) = self.runs.get_mut(&chat) else {
            return;
        };
        let (given, changed, removed) = match run.given.take() {
            Some(mut given) if continued => {
                let (changed, removed) = merged(&mut given, &listed);
                (given, changed, removed)
            }
            None if continued => {
                let mut given = fresh(&listed);
                given.first_unknown = true;
                (given, Vec::new(), Vec::new())
            }
            _ => (fresh(&listed), Vec::new(), Vec::new()),
        };
        run.given = Some(given);
        if changed.is_empty() && removed.is_empty() {
            return;
        }
        let removed = (removed.into_iter())
            .map(|name| {
                let title = self.title_of(&name);
                ToolNamed::new(name, title)
            })
            .collect();
        self.say(now, chat, Note::ToolsChanged { changed, removed });
    }

    /// The title of the tool `name`, which a chat is no longer served:
    /// CAF's own's as it's listed, the app's as it registered it, if it
    /// still has, and otherwise its name.
    fn title_of(&self, name: &str) -> String {
        if let Some(tool) = CafTool::named(name) {
            return Listed::of(listing(&[tool], &[]).remove(0)).title;
        }
        self.app_spec(name)
            .map_or_else(|| name.to_owned(), |spec| spec.title.clone())
    }
}

/// A record of a new session, given `listed`.
fn fresh(listed: &[Listed]) -> GivenTools {
    let mut given = GivenTools::default();
    for tool in listed {
        (given.tools).insert(
            tool.name.clone(),
            GivenTool::new(tool.print.clone(), tool.print.clone()),
        );
    }
    given
}

/// Brings `given` up to `listed`, what its session is served as it's opened
/// again: a tool served for the first time is added, as the session sees
/// it as it is now; one served differently than when the chat was last
/// opened, or served again, is changed; and one no longer served, that
/// was then, is removed, though kept, as the session still knows it. The
/// tools changed, in the order they're listed, and the names of those
/// removed.
fn merged(given: &mut GivenTools, listed: &[Listed]) -> (Vec<ToolNamed>, Vec<String>) {
    let mut changed = Vec::new();
    for tool in listed {
        match given.tools.get_mut(&tool.name) {
            None => {
                (given.tools).insert(
                    tool.name.clone(),
                    GivenTool::new(tool.print.clone(), tool.print.clone()),
                );
            }
            Some(had) => {
                if !had.served || had.last != tool.print {
                    changed.push(ToolNamed::new(tool.name.clone(), tool.title.clone()));
                }
                had.last.clone_from(&tool.print);
                had.served = true;
            }
        }
    }
    let mut removed = Vec::new();
    for (name, had) in &mut given.tools {
        if had.served && !listed.iter().any(|tool| tool.name == *name) {
            had.served = false;
            removed.push(name.clone());
        }
    }
    (changed, removed)
}

/// What a session continued is told of its tools, after CAF's own
/// instructions, `host` being the app's name: those it's served now
/// (`listed`) whose definitions differ from those it began with (as
/// `given` says), each whole, and those it had and isn't served now. If
/// it isn't known what the session was given, every tool it's served,
/// said to perhaps have changed: as of a chat saved before CAF kept it, or
/// a session the app continues itself
/// ([`SessionChoice::Continue`](crate::SessionChoice::Continue)),
/// which may never have had CAF's tools at all. Each tool is named as the
/// agent calls it (`name`). `None` if nothing changed.
///
/// Kept to [`MOST_TOOLS_NOTE`]: tools are given whole, in the order
/// they're listed, while they fit with a line for each of the rest, and
/// the rest each have that line; then the names of those removed. If even
/// so it's too long, it says as many as fit, in that order, and how many
/// more there are. The cap bounds what CAF says of the tools: its opening
/// names `host` as the app gave it, however long, so an app's name of
/// thousands of bytes takes the note past it.
pub(super) fn tools_note(
    host: &str,
    given: Option<&GivenTools>,
    listed: &[Listed],
    name: impl Fn(&str) -> String,
) -> Option<String> {
    let unknown = given.is_none_or(|given| given.first_unknown);
    let changed: Vec<&Listed> = (listed.iter())
        .filter(|tool| {
            unknown
                || (given.and_then(|given| given.tools.get(&tool.name)))
                    .is_some_and(|had| had.first != tool.print)
        })
        .collect();
    let removed: Vec<String> = given.map_or_else(Vec::new, |given| {
        (given.tools.keys())
            .filter(|had| !listed.iter().any(|tool| tool.name == **had))
            .map(|had| name(had))
            .collect()
    });
    if changed.is_empty() && removed.is_empty() {
        return None;
    }
    let (have, are) = if unknown {
        ("may have", "may be")
    } else {
        ("have", "are")
    };
    let mut note = format!(
        "The tools {host} gives you {have} changed since this conversation began. The \
         definitions of them you were shown earlier in this conversation {are} out of date: use \
         the ones below instead, even where they disagree with what you saw before, and don't \
         tell the user something is unavailable because an earlier definition lacked it."
    );
    let wholes: Vec<String> = (changed.iter())
        .map(|tool| {
            let definition = json!({
                "title": tool.definition["title"],
                "description": tool.definition["description"],
                "inputSchema": tool.definition["inputSchema"],
            });
            format!("<tool name=\"{}\">{definition}</tool>", name(&tool.name))
        })
        .collect();
    let lines: Vec<String> = (changed.iter())
        .map(|tool| {
            format!(
                "`{}` changed, and its current definition was too long to include here: its \
                 input may differ from what you saw.",
                name(&tool.name)
            )
        })
        .collect();
    // What the lines of the tools from each on take, each after a newline.
    let mut rest = vec![0; lines.len() + 1];
    for at in (0..lines.len()).rev() {
        rest[at] = rest[at + 1] + 1 + lines[at].len();
    }
    // How long the note may be before what ends it if it's cut short: the
    // ending after those changed is the longer.
    let total = changed.len() + removed.len();
    let room = MOST_TOOLS_NOTE - more(total, false).len();
    // The tools changed come before those removed: their definitions
    // matter more, as a call to a tool gone just fails. With tools
    // removed, those changed are fitted within the room left for what
    // ends a note cut short, so any cut falls among the names after.
    let most = if removed.is_empty() {
        MOST_TOOLS_NOTE
    } else {
        room
    };
    // Each piece: its text, its line if it's a tool given whole, and how
    // many tools it names.
    let mut pieces: Vec<(String, Option<String>, usize)> = Vec::new();
    let mut used = note.len() + 1;
    let mut whole = true;
    for (at, (tool, line)) in wholes.iter().zip(&lines).enumerate() {
        whole = whole && used + 1 + tool.len() + rest[at + 1] <= most;
        let gap = if at == 0 { "\n\n" } else { "\n" };
        if whole {
            pieces.push((format!("{gap}{tool}"), Some(format!("{gap}{line}")), 1));
        } else {
            pieces.push((format!("{gap}{line}"), None, 1));
        }
        used += 1 + if whole { tool.len() } else { line.len() };
    }
    for (at, name) in removed.iter().enumerate() {
        let lead = if at == 0 { GONE } else { ", " };
        pieces.push((format!("{lead}{name}"), None, 1));
    }
    let end = if removed.is_empty() { "" } else { "." };
    let all = note.len() + (pieces.iter()).map(|(text, ..)| text.len()).sum::<usize>() + end.len();
    if all <= MOST_TOOLS_NOTE {
        pieces.iter().for_each(|(text, ..)| note.push_str(text));
        note.push_str(end);
        return Some(note);
    }
    // Too long even so: as many as fit, then how many more there are,
    // among those removed if it's come to them. A tool given whole that
    // didn't fit would have its line, but none can fail to today: one is
    // given whole only if it fits with all before it and a line for each
    // changed after it, within the room if tools were removed, and
    // otherwise within the most, when nothing is cut. The line is a
    // guard, should that change.
    let mut left = total;
    for (at, (text, line, tools)) in pieces.iter().enumerate() {
        let fits = |text: &String| note.len() + text.len() <= room;
        let Some(text) = Some(text)
            .filter(|text| fits(text))
            .or(line.as_ref().filter(|line| fits(line)))
        else {
            note.push_str(&more(left, at > wholes.len()));
            return Some(note);
        };
        note.push_str(text);
        left -= tools;
    }
    note.push_str(end);
    Some(note)
}

/// What ends a note cut short, `left` tools not named: among the names of
/// those removed if `removing`, and otherwise after those changed.
fn more(left: usize, removing: bool) -> String {
    let (tools, are) = if left == 1 {
        ("tool", "is")
    } else {
        ("tools", "are")
    };
    if removing {
        format!(", \u{2026}and {left} more {tools}.")
    } else {
        format!("\n\u{2026}and {left} more {tools} that changed or {are} no longer available.")
    }
}

/// How the names of the tools a session had and isn't served now begin.
const GONE: &str = "\n\nThese tools are no longer available, so don't call them: ";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The app's tool `name`, its description `long` bytes long, listed.
    fn listed(name: &str, long: usize) -> Listed {
        let spec = crate::tool::AppToolSpec::new(name, name, crate::tool::Hints::default(), false)
            .with_definition("x".repeat(long), json!({ "type": "object" }));
        Listed::of(listing(&[], &[AppListing::from(&spec)]).remove(0))
    }

    /// A record of a session that began with each of `listed` as something
    /// else.
    fn changed_since(listed: &[Listed]) -> GivenTools {
        let mut given = GivenTools::default();
        for tool in listed {
            let old = Fingerprint("0".repeat(64));
            given
                .tools
                .insert(tool.name.clone(), GivenTool::new(old.clone(), old));
        }
        given
    }

    #[test]
    fn tools_too_long_to_give_whole_are_named_in_a_line_each() {
        let tools = [
            listed("small", 100),
            listed("big", 20_000),
            listed("bigger", 20_000),
            listed("tiny", 10),
        ];
        let given = changed_since(&tools);
        let note = tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note");
        assert!(note.len() <= MOST_TOOLS_NOTE, "{}", note.len());
        assert!(note.contains("<tool name=\"small\">"));
        assert!(note.contains("<tool name=\"big\">"));
        // Once one doesn't fit, the rest each have a line, in order, even
        // one that would.
        let line = |name: &str| {
            format!(
                "`{name}` changed, and its current definition was too long to include here: \
                 its input may differ from what you saw."
            )
        };
        assert!(note.ends_with(&format!("</tool>\n{}\n{}", line("bigger"), line("tiny"))));
        assert!(!note.contains("<tool name=\"tiny\">"));
    }

    #[test]
    fn the_whole_note_stays_within_its_most() {
        // Each fits alone, but not with what's after it.
        let tools: Vec<Listed> = (0..3).map(|at| listed(&format!("t{at}"), 15_000)).collect();
        let mut given = changed_since(&tools);
        given.tools.insert(
            "gone".into(),
            GivenTool::new(Fingerprint("0".repeat(64)), Fingerprint("0".repeat(64))),
        );
        let note = tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note");
        assert!(note.len() <= MOST_TOOLS_NOTE, "{}", note.len());
        assert_eq!(note.matches("<tool name=").count(), 2);
        assert!(note.ends_with("so don't call them: gone."));
    }

    #[test]
    fn tools_are_named_as_the_agent_calls_them() {
        let tools = [listed("trim_clip", 10)];
        let mut given = changed_since(&tools);
        given.tools.insert(
            "Edit".into(),
            GivenTool::new(Fingerprint("0".repeat(64)), Fingerprint("0".repeat(64))),
        );
        let claude =
            crate::profiles::ProfileChoice::Builtin(crate::profiles::Builtin::ClaudeAgentAcp);
        let note = tools_note("Clips", Some(&given), &tools, |name| {
            claude.caf_tool_name(name)
        })
        .expect("a note");
        assert!(note.contains("<tool name=\"mcp__caf__trim_clip\">"));
        assert!(note.ends_with("don't call them: mcp__caf__Edit."));
        let other = crate::profiles::ProfileChoice::Cautious;
        assert_eq!(other.caf_tool_name("trim_clip"), "trim_clip");
    }

    #[test]
    fn nothing_changed_is_no_note() {
        let tools = [listed("trim_clip", 10)];
        let mut given = GivenTools::default();
        given.tools.insert(
            "trim_clip".into(),
            GivenTool::new(tools[0].print.clone(), tools[0].print.clone()),
        );
        assert_eq!(
            tools_note("Clips", Some(&given), &tools, str::to_owned),
            None
        );
        // Nor is a session with no tools, even one not known.
        assert_eq!(tools_note("Clips", None, &[], str::to_owned), None);
    }

    /// A record of a session that had each of `listed` as something else,
    /// and `gone` too, which it isn't served now.
    fn changed_and_gone(listed: &[Listed], gone: &[String]) -> GivenTools {
        let mut given = changed_since(listed);
        for name in gone {
            let old = Fingerprint("0".repeat(64));
            given
                .tools
                .insert(name.clone(), GivenTool::new(old.clone(), old));
        }
        given
    }

    #[test]
    fn however_many_tools_changed_the_note_is_never_longer_than_its_most() {
        let tools: Vec<Listed> = (0..300)
            .map(|at| listed(&format!("tool_{at:03}"), 200))
            .collect();
        let gone: Vec<String> = (0..2000)
            .map(|at| format!("a_tool_no_longer_served_with_a_long_name_{at:04}"))
            .collect();
        let given = changed_and_gone(&tools, &gone);
        let note = tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note");
        assert!(note.len() <= MOST_TOOLS_NOTE, "{}", note.len());
        // As many as fit, in order, and how many more there are.
        assert!(note.contains("`tool_000` changed"));
        let named = note.matches(" changed, and its").count();
        let more = 300 + 2000 - named;
        assert!(
            note.ends_with(&format!(
                "\n\u{2026}and {more} more tools that changed or are no longer available."
            )),
            "{}",
            &note[note.len() - 200..]
        );

        // Fewer changed, so it comes to those removed: it ends among them.
        let few = &tools[..3];
        let given = changed_and_gone(few, &gone);
        let note = tools_note("Clips", Some(&given), few, str::to_owned).expect("a note");
        assert!(note.len() <= MOST_TOOLS_NOTE, "{}", note.len());
        assert_eq!(note.matches("<tool name=").count(), 3);
        let listed = note.matches("a_tool_no_longer_served").count();
        assert!(listed > 0 && listed < 2000);
        assert!(
            note.ends_with(&format!(", \u{2026}and {} more tools.", 2000 - listed)),
            "{}",
            &note[note.len() - 200..]
        );
    }

    #[test]
    fn a_first_tool_too_long_alone_has_a_line() {
        let tools = [listed("huge", MOST_TOOLS_NOTE), listed("small", 10)];
        let given = changed_since(&tools);
        let note = tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note");
        assert!(note.len() <= MOST_TOOLS_NOTE);
        assert!(note.contains("\n\n`huge` changed, and its current definition was too long"));
        assert!(note.ends_with("\n`small` changed, and its current definition was too long to include here: its input may differ from what you saw."));
        assert!(!note.contains("<tool"));
    }

    #[test]
    fn a_note_exactly_its_most_long_is_given_whole() {
        let note_of = |long: usize| {
            let tools = [listed("exact", long)];
            let given = changed_since(&tools);
            tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note")
        };
        let short = note_of(10);
        let long = 10 + MOST_TOOLS_NOTE - short.len();
        let exact = note_of(long);
        assert_eq!(exact.len(), MOST_TOOLS_NOTE);
        assert!(exact.contains("<tool name=\"exact\">"));
        // A byte more, and it's a line.
        let over = note_of(long + 1);
        assert!(!over.contains("<tool"));
        assert!(over.contains("`exact` changed"));
    }

    /// A note of the tool `exact` changed, its description `long` bytes
    /// long, and the tools `gone` removed.
    fn exact_and_gone(long: usize, gone: &[String]) -> String {
        let tools = [listed("exact", long)];
        let given = changed_and_gone(&tools, gone);
        tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note")
    }

    #[test]
    fn a_tool_changed_is_always_named_however_near_its_most_the_note_is() {
        let gone = ["gone".to_owned()];
        let short = exact_and_gone(10, &[]).len();
        // Each length from well within its most to past it, the tool
        // removed after it or not.
        let longs = (10 + MOST_TOOLS_NOTE - short - 200)..(10 + MOST_TOOLS_NOTE - short + 2);
        for long in longs.clone() {
            for gone in [&gone[..], &[]] {
                let note = exact_and_gone(long, gone);
                assert!(note.len() <= MOST_TOOLS_NOTE, "{long}: {}", note.len());
                assert!(
                    note.contains("<tool name=\"exact\">") || note.contains("`exact` changed"),
                    "{long}, {gone:?}: {}",
                    &note[note.len().saturating_sub(300)..]
                );
            }
        }
        // And the tool removed is named, or counted as one more.
        for long in longs {
            let note = exact_and_gone(long, &gone);
            assert!(
                note.ends_with("them: gone.") || note.ends_with(&more(1, false)),
                "{long}"
            );
        }
    }

    #[test]
    fn a_note_cut_at_the_first_tool_removed_says_how_many_more_after_those_changed() {
        let gone = ["a_tool_long_gone_by_now".to_owned()];
        let short = exact_and_gone(10, &[]).len();
        // The tool changed just fits, with room for how many more there
        // are, and the name of the one removed doesn't.
        let room = MOST_TOOLS_NOTE - more(2, false).len();
        let note = exact_and_gone(10 + room - short, &gone);
        assert!(note.len() <= MOST_TOOLS_NOTE, "{}", note.len());
        assert!(
            note.ends_with(
                "</tool>\n\u{2026}and 1 more tool that changed or is no longer available."
            ),
            "{}",
            &note[note.len() - 200..]
        );
    }

    #[test]
    fn one_more_is_a_tool() {
        assert_eq!(
            more(1, false),
            "\n\u{2026}and 1 more tool that changed or is no longer available."
        );
        assert_eq!(
            more(2, false),
            "\n\u{2026}and 2 more tools that changed or are no longer available."
        );
        assert_eq!(more(1, true), ", \u{2026}and 1 more tool.");
        assert_eq!(more(3, true), ", \u{2026}and 3 more tools.");
    }

    #[test]
    fn every_tool_changed_is_named_when_one_was_removed_too() {
        let gone = ["gone".to_owned()];
        // Three tools given whole, then five only ever too long, each a
        // line, and the note's length swept past its most.
        for long in 10_300..10_700 {
            let tools: Vec<Listed> = (0..8)
                .map(|at| listed(&format!("t{at}"), if at < 3 { long } else { 5_000 }))
                .collect();
            let given = changed_and_gone(&tools, &gone);
            let note = tools_note("Clips", Some(&given), &tools, str::to_owned).expect("a note");
            assert!(note.len() <= MOST_TOOLS_NOTE, "{long}: {}", note.len());
            for at in 0..8 {
                assert!(
                    note.contains(&format!("<tool name=\"t{at}\">"))
                        || note.contains(&format!("`t{at}` changed")),
                    "{long}: t{at} isn't named: {}",
                    &note[note.len().saturating_sub(800)..]
                );
            }
        }
    }
}
