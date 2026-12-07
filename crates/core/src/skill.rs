//! Skills: instructions the app or the user wrote down for the agent, which
//! it reads when it needs them.
//!
//! A skill is a folder holding a `SKILL.md`, in the Agent Skills format:
//! YAML frontmatter, with the skill's `name` and `description`, and then
//! its body, in Markdown. The app gives CAF the places to find them as it
//! starts (in the tokio kit, `Config::skills`), and each chat chooses
//! among them ([`Tools::skills`](crate::Tools::skills)).
//!
//! # Who reads them
//!
//! The core never touches a file. As a chat's session is about to open,
//! it asks the tools driver for the chat's catalogue
//! ([`ToolDirective::ReadSkills`](crate::directive::ToolDirective::ReadSkills)),
//! and waits for the answer ([`SkillEvent::Read`](crate::event::SkillEvent::Read))
//! before opening the session, for at most
//! [`Timers::skills_read`](crate::host::Timers::skills_read): past it, the
//! session opens without skills, and the chat says so
//! ([`Note::SkillsUnread`](crate::chat::Note::SkillsUnread)). What the
//! core knows of each skill is its [`SkillInfo`]: never its body, nor its
//! files.
//!
//! # How they're used
//!
//! - **The model** is told of the skills it may use in its system prompt
//!   ([`listing`]), and uses one with CAF's tool `Skill`
//!   ([`CafTool::Skill`](crate::tool::CafTool::Skill)), which is served to
//!   any chat with skills. It runs without asking anyone, as it only
//!   reads.
//! - **The user** uses one by starting a message with `/name`, then what
//!   to give it: the core asks the tools driver to load it
//!   ([`ToolDirective::LoadSkill`](crate::directive::ToolDirective::LoadSkill)),
//!   and sends the agent what the user typed with the skill's text. The
//!   message is kept as typed, marked with the skill it ran
//!   ([`UserMessage::skill`](crate::chat::UserMessage::skill)).
//!
//! # What's saved
//!
//! Nothing but that mark. Which skills a chat may use, and whether it
//! trusts its project's, are given again when it's restored, and the
//! catalogue is read again as its session opens.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The most a skill's `SKILL.md` may be, in bytes: a bigger one is listed,
/// but can't be used ([`SkillProblem::TooBig`]).
pub const MOST_SKILL_FILE: usize = 64 << 10;

/// The most skills a chat may have, from all its sources: past it, the
/// rest are left out, in the order they're found.
pub const MOST_SKILLS: usize = 256;

/// The most skills a chat may have from its project
/// ([`SkillSource::Project`]), of [`MOST_SKILLS`].
pub const MOST_PROJECT_SKILLS: usize = 128;

/// The most folders looked in to find a chat's skills, from all its
/// sources: past it, no more are looked in.
pub const MOST_SKILL_FOLDERS: usize = 2048;

/// The most one skill embedded in the app may be, in bytes, its files all
/// told.
pub const MOST_EMBEDDED_SKILL: usize = 16 << 20;

/// The longest a skill's name may be, in bytes.
pub const MOST_SKILL_NAME: usize = 64;

/// The longest a skill's description may be, in characters.
pub const MOST_SKILL_DESCRIPTION: usize = 1024;

/// The most the listing of a chat's skills in its system prompt may be,
/// in bytes ([`listing`]).
pub const MOST_SKILL_LISTING: usize = 8 << 10;

/// What the core and viewers know of one of a chat's skills: what it's
/// called and what it's for, never its body.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SkillInfo {
    /// Its name, as the model and the user use it: `/name`. That of its
    /// folder, or, for one whose `SKILL.md` can't be read, the folder's.
    pub name: String,
    /// What it's for, as its `SKILL.md` says: what the model chooses by.
    /// Empty if it says nothing, or can't be read.
    pub description: String,
    /// What to give it, as its `argument-hint` says, such as `[file]`: for
    /// the user, beside `/name`.
    pub argument_hint: Option<String>,
    /// Whether the user may use it, with `/name`: unless its
    /// `user-invocable` is false.
    pub user_invocable: bool,
    /// Whether the model may use it, and is told of it: unless its
    /// `disable-model-invocation` is true.
    pub model_invocable: bool,
    /// Where it came from.
    pub source: SkillSource,
    /// Why it can't be used, if it can't. A skill that can't be used is
    /// still listed, so the user can see why, but the model is never told
    /// of it.
    pub problem: Option<SkillProblem>,
}

impl SkillInfo {
    /// The skill `name`, for what `description` says, from `source`: the
    /// user and the model may both use it, it takes no hint, and nothing's
    /// wrong with it.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        source: SkillSource,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            argument_hint: None,
            user_invocable: true,
            model_invocable: true,
            source,
            problem: None,
        }
    }

    /// The same, with `hint` for what to give it.
    #[must_use]
    pub fn with_argument_hint(mut self, hint: impl Into<String>) -> Self {
        self.argument_hint = Some(hint.into());
        self
    }

    /// The same, which only the user may use.
    #[must_use]
    pub fn user_only(mut self) -> Self {
        self.model_invocable = false;
        self
    }

    /// The same, which only the model may use.
    #[must_use]
    pub fn model_only(mut self) -> Self {
        self.user_invocable = false;
        self
    }

    /// The same, which can't be used, for `problem`.
    #[must_use]
    pub fn with_problem(mut self, problem: SkillProblem) -> Self {
        self.problem = Some(problem);
        self
    }

    /// Whether it can be used: whether nothing's wrong with it.
    #[must_use]
    pub fn usable(&self) -> bool {
        self.problem.is_none()
    }
}

/// Where a skill came from. Each that's on disk holds the skill's own
/// folder.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum SkillSource {
    /// The app's own, built into it. Its files are written, read-only, to a
    /// folder of CAF's each time CAF starts, so the model can read them.
    Embedded,
    /// A folder of skills the app gave.
    Folder(PathBuf),
    /// The user's own, in `~/.agents/skills`.
    Personal(PathBuf),
    /// The chat's project's, in a `.agents/skills` folder in the chat's
    /// folder or one above it, up to its repository's root: read only for a
    /// chat that trusts its project
    /// ([`OpenChat::trust_project`](crate::OpenChat::trust_project)).
    Project(PathBuf),
    /// Nowhere: named by [`SkillChoice::Only`] but found in no source, for
    /// a skill whose problem is [`Missing`](SkillProblem::Missing).
    Nowhere,
}

/// Why a skill can't be used.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum SkillProblem {
    /// Its name isn't one: 1 to 64 lowercase letters, digits and hyphens,
    /// with no hyphen first, last or twice in a row.
    BadName,
    /// Its name isn't its folder's.
    NameMismatch {
        /// The folder's name.
        folder: String,
    },
    /// It has no description.
    NoDescription,
    /// Its description is longer than
    /// [`MOST_SKILL_DESCRIPTION`] characters.
    DescriptionTooLong,
    /// Its `SKILL.md` is bigger than [`MOST_SKILL_FILE`], or, embedded in
    /// the app, it's bigger than [`MOST_EMBEDDED_SKILL`].
    TooBig,
    /// It asks for something CAF doesn't do, by this field of its
    /// frontmatter, such as `allowed-tools`.
    Unsupported(String),
    /// It runs shell commands as it's loaded (`` !`cmd` ``, or a block
    /// fenced with ```` ```! ````), which CAF doesn't.
    ShellLines,
    /// It takes its arguments by number (`$ARGUMENTS[N]`), which CAF
    /// doesn't split. A bare `$N` isn't one: it's left as text.
    NumberedArguments,
    /// Its frontmatter isn't YAML CAF can read: why.
    BadFrontmatter(String),
    /// Its `SKILL.md` couldn't be read: why.
    Unreadable(String),
    /// It's nowhere: named by [`SkillChoice::Only`] and found in no
    /// source, or gone since it was listed.
    Missing,
    /// Loading it, for the user's `/name`, took longer than CAF waited:
    /// [`Timers::skills_read`](crate::host::Timers::skills_read), this many
    /// milliseconds. It may load next time.
    TooSlow {
        /// How long CAF waited, in milliseconds.
        ms: u64,
    },
}

impl SkillProblem {
    /// What's wrong, as words to follow "can't be used: ", such as "its
    /// name isn't its folder's, `review`".
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::BadName => format!(
                "its name isn't one: 1 to {MOST_SKILL_NAME} lowercase letters, digits and \
                 hyphens, with no hyphen first, last or twice in a row"
            ),
            Self::NameMismatch { folder } => format!("its name isn't its folder's, `{folder}`"),
            Self::NoDescription => "it has no description".to_owned(),
            Self::DescriptionTooLong => {
                format!("its description is longer than {MOST_SKILL_DESCRIPTION} characters")
            }
            Self::TooBig => format!(
                "it's too big: a SKILL.md may be at most {} KiB, and a skill built into the \
                 app {} MiB",
                MOST_SKILL_FILE >> 10,
                MOST_EMBEDDED_SKILL >> 20
            ),
            Self::Unsupported(field) => format!("it uses `{field}`, which CAF doesn't support"),
            Self::ShellLines => {
                "it runs shell commands as it's loaded, which CAF doesn't support".to_owned()
            }
            Self::NumberedArguments => {
                "it takes its arguments by number ($ARGUMENTS[N]), which CAF doesn't support"
                    .to_owned()
            }
            Self::BadFrontmatter(why) => format!("its frontmatter can't be read: {why}"),
            Self::Unreadable(why) => format!("its SKILL.md can't be read: {why}"),
            Self::Missing => "it can't be found".to_owned(),
            Self::TooSlow { ms } => {
                // Whole seconds as such: "3 s", not "3.0 s".
                let seconds = Duration::from_millis(*ms).as_secs_f64();
                format!("it took longer than {seconds} s to load")
            }
        }
    }
}

/// Which of the app's skills a chat may use
/// ([`Tools::skills`](crate::Tools::skills)).
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum SkillChoice {
    /// All of them: the default.
    #[default]
    All,
    /// Only these, by name. One found in no source is listed as
    /// [`Missing`](SkillProblem::Missing), and the chat opens all the same.
    Only(Vec<String>),
    /// None.
    None,
}

impl SkillChoice {
    /// Only the skills `names`, each once, in the order given.
    #[must_use]
    pub fn only<S: Into<String>>(names: impl IntoIterator<Item = S>) -> Self {
        let mut only = Vec::new();
        for name in names {
            let name = name.into();
            if !only.contains(&name) {
                only.push(name);
            }
        }
        Self::Only(only)
    }
}

/// What loading a skill came to: the tools driver's answer, for the model
/// or the user.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", content = "value")]
pub enum SkillLoad {
    /// It loaded.
    Loaded {
        /// What the agent is given: "Base directory for this skill: "
        /// and the skill's folder, a blank line, and its body, with what
        /// it was given put in.
        text: String,
    },
    /// The chat has no skill of that name.
    Unknown {
        /// The name of the chat's skill most like it, if any is.
        suggestion: Option<String>,
    },
    /// It's the chat's, but can't be used.
    Unusable(SkillProblem),
    /// Only the user may use it: the model asked.
    UserOnly,
    /// It was the chat's, but is gone from where it was found.
    Gone,
    /// Reading it failed: why.
    Failed(String),
}

/// The listing of `skills` for the system prompt: "The following skills
/// are available for use with the Skill tool:", a blank line, and a line
/// "- name: description" for each the model may use and can be, in the
/// order given. At most [`MOST_SKILL_LISTING`] bytes: past it,
/// descriptions are left off from the end first, then skills, with
/// "…and N more skills". `None` if no skill is listed.
///
/// A description is put on one line, its white space each a space.
#[must_use]
pub fn listing(skills: &[SkillInfo]) -> Option<String> {
    const HEAD: &str = "The following skills are available for use with the Skill tool:\n\n";
    let listed: Vec<&SkillInfo> = (skills.iter())
        .filter(|skill| skill.model_invocable && skill.usable())
        .collect();
    if listed.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = (listed.iter())
        .map(|skill| {
            let description = skill.description.split_whitespace().collect::<Vec<_>>();
            if description.is_empty() {
                format!("- {}", skill.name)
            } else {
                format!("- {}: {}", skill.name, description.join(" "))
            }
        })
        .collect();
    let more_line = |more: usize| match more {
        0 => String::new(),
        1 => "…and 1 more skill".to_owned(),
        more => format!("…and {more} more skills"),
    };
    let size = |lines: &[String], more: usize| {
        let more = more_line(more);
        let parts = lines.len() + usize::from(!more.is_empty());
        HEAD.len() + lines.iter().map(String::len).sum::<usize>() + more.len() + parts - 1
    };
    // Descriptions go first, from the end.
    let mut at = lines.len();
    while at > 0 && size(&lines, 0) > MOST_SKILL_LISTING {
        at -= 1;
        lines[at] = format!("- {}", listed[at].name);
    }
    // Then skills, from the end, with a line saying how many.
    let mut more = 0;
    while !lines.is_empty() && size(&lines, more) > MOST_SKILL_LISTING {
        lines.pop();
        more += 1;
    }
    let mut listing = HEAD.to_owned();
    listing.push_str(&lines.join("\n"));
    if more > 0 {
        if !lines.is_empty() {
            listing.push('\n');
        }
        listing.push_str(&more_line(more));
    }
    Some(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, description: &str) -> SkillInfo {
        SkillInfo::new(name, description, SkillSource::Embedded)
    }

    #[test]
    fn the_listing_has_only_the_skills_the_model_may_use() {
        let skills = [
            skill("review", "Reviews a change."),
            skill("deploy", "Deploys.").user_only(),
            skill("broken", "Broken.").with_problem(SkillProblem::ShellLines),
            skill("notes", "Takes notes,\n  briefly.").model_only(),
        ];
        assert_eq!(
            listing(&skills).as_deref(),
            Some(
                "The following skills are available for use with the Skill tool:\n\n\
                 - review: Reviews a change.\n\
                 - notes: Takes notes, briefly."
            )
        );
        assert_eq!(listing(&skills[1..3]), None);
        assert_eq!(listing(&[]), None);
    }

    #[test]
    fn a_long_listing_loses_descriptions_from_the_end_first() {
        let long = "x".repeat(1000);
        let skills: Vec<_> = (0..10)
            .map(|n| skill(&format!("skill-{n}"), &long))
            .collect();
        let listed = listing(&skills).unwrap();
        assert!(listed.len() <= MOST_SKILL_LISTING);
        assert!(listed.contains(&format!("- skill-7: {long}\n- skill-8\n- skill-9")));
        assert!(listed.ends_with("- skill-9"));
    }

    #[test]
    fn a_listing_too_long_without_descriptions_loses_skills_from_the_end() {
        let skills: Vec<_> = (0..256)
            .map(|n| skill(&format!("{n:0>60}"), "What it does."))
            .collect();
        let listed = listing(&skills).unwrap();
        assert!(listed.len() <= MOST_SKILL_LISTING);
        let lines: Vec<_> = listed.lines().skip(2).collect();
        let shown = lines.len() - 1;
        assert!(shown > 100);
        assert_eq!(lines[0], format!("- {:0>60}", 0));
        assert_eq!(lines[shown - 1], format!("- {:0>60}", shown - 1));
        assert_eq!(lines[shown], format!("…and {} more skills", 256 - shown));
        // Nothing more would have fitted.
        assert!(listed.len() + 64 > MOST_SKILL_LISTING);
    }

    #[test]
    fn every_problem_has_words() {
        let cases = [
            (SkillProblem::BadName, "its name isn't one"),
            (
                SkillProblem::NameMismatch {
                    folder: "review".to_owned(),
                },
                "its name isn't its folder's, `review`",
            ),
            (SkillProblem::NoDescription, "it has no description"),
            (
                SkillProblem::DescriptionTooLong,
                "its description is longer than 1024 characters",
            ),
            (SkillProblem::TooBig, "it's too big"),
            (
                SkillProblem::Unsupported("allowed-tools".to_owned()),
                "it uses `allowed-tools`, which CAF doesn't support",
            ),
            (SkillProblem::ShellLines, "it runs shell commands"),
            (
                SkillProblem::NumberedArguments,
                "it takes its arguments by number ($ARGUMENTS[N]), which CAF doesn't support",
            ),
            (
                SkillProblem::BadFrontmatter("no name".to_owned()),
                "its frontmatter can't be read: no name",
            ),
            (
                SkillProblem::Unreadable("permission denied".to_owned()),
                "its SKILL.md can't be read: permission denied",
            ),
            (SkillProblem::Missing, "it can't be found"),
            (
                SkillProblem::TooSlow { ms: 1500 },
                "it took longer than 1.5 s to load",
            ),
        ];
        for (problem, starts) in cases {
            let words = problem.words();
            assert!(words.starts_with(starts), "{problem:?}: {words}");
            assert!(!words.ends_with('.'), "{problem:?}: {words}");
        }
    }
}
