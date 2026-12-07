//! Where the app's skills come from ([`Config::skills`](crate::Config::skills)),
//! and how the tools driver reads and loads them. See
//! [`caf_core::skill`] for what a skill is, and how the model and the user
//! use one.
//!
//! *Drafted:* the sources can be given, but nothing reads them yet.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use caf_core::skill::{SkillInfo, SkillLoad};

/// Where the app's skills come from, in order: a skill's name is the first
/// source's to hold it, and a later one of the same name is left out, even
/// if the first can't be used, so a broken copy is never silently swapped
/// for another. None by default, so a chat has no skills.
///
/// ```ignore
/// let skills = Skills::new()
///     .embedded(EmbeddedSkill::new("house-style").text("SKILL.md", include_str!("skills/house-style/SKILL.md")))
///     .folder("/opt/my-app/skills")
///     .personal()
///     .project();
/// ```
#[derive(Clone, Debug, Default)]
pub struct Skills {
    /// The sources, in the order given.
    sources: Vec<Source>,
}

/// One of the app's sources of skills.
#[derive(Clone, Debug)]
#[expect(dead_code, reason = "CAF-27's build reads them")]
enum Source {
    /// A skill built into the app.
    Embedded(EmbeddedSkill),
    /// A folder of skill folders.
    Folder(PathBuf),
    /// The user's own, in `~/.agents/skills`.
    Personal,
    /// The chat's project's, in `.agents/skills` up to its repository's
    /// root.
    Project,
}

impl Skills {
    /// No sources: no skills.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With `skill`, built into the app, next. Its files are written,
    /// read-only, to a folder of CAF's own beside the tools driver's
    /// ([`ToolsConfig::folder`](crate::ToolsConfig::folder)) each time CAF
    /// starts, replacing what was there, so the model can read the files
    /// its `SKILL.md` points to. It's listed as
    /// [`SkillSource::Embedded`](caf_core::skill::SkillSource::Embedded).
    #[must_use]
    pub fn embedded(mut self, skill: EmbeddedSkill) -> Self {
        self.sources.push(Source::Embedded(skill));
        self
    }

    /// With the skills in `folder` next: each of its folders holding a
    /// `SKILL.md` is a skill, read in order of their names. Read again for
    /// each chat, as its session opens, so a skill added or changed there
    /// is seen by the next chat to open. One not there is no skills, not
    /// an error.
    #[must_use]
    pub fn folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.sources.push(Source::Folder(folder.into()));
        self
    }

    /// With the user's own skills next, those in `~/.agents/skills`, as
    /// other agents read them.
    #[must_use]
    pub fn personal(mut self) -> Self {
        self.sources.push(Source::Personal);
        self
    }

    /// With the chat's project's skills next, for a chat that trusts its
    /// project ([`OpenChat::trust_project`](caf_core::OpenChat::trust_project)):
    /// those in `.agents/skills` in the chat's folder and each folder
    /// above it, nearest first, up to the root of the git repository it's
    /// in, or only the chat's folder if it's in none. At most
    /// [`MOST_PROJECT_SKILLS`](caf_core::skill::MOST_PROJECT_SKILLS) of
    /// them. A chat that doesn't trust its project has none of them.
    #[must_use]
    pub fn project(mut self) -> Self {
        self.sources.push(Source::Project);
        self
    }

    /// Whether there are no sources.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }
}

/// A skill built into the app: its `SKILL.md` and any other files it has,
/// by their paths within the skill's folder.
///
/// ```ignore
/// EmbeddedSkill::new("house-style")
///     .text("SKILL.md", include_str!("skills/house-style/SKILL.md"))
///     .file("logo.png", include_bytes!("skills/house-style/logo.png"))
/// ```
#[derive(Clone, Debug)]
pub struct EmbeddedSkill {
    /// Its name: its folder's.
    #[expect(dead_code, reason = "CAF-27's build reads it")]
    name: String,
    /// Its files, by path within its folder, in the order given.
    files: Vec<(String, Cow<'static, [u8]>)>,
}

impl EmbeddedSkill {
    /// The skill `name`, with no files yet. It needs a `SKILL.md`, whose
    /// `name` is `name`, or it's listed as one that can't be used.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            files: Vec::new(),
        }
    }

    /// With the file at `path` within its folder, such as `SKILL.md` or
    /// `scripts/check.sh`, holding `bytes`. A path that isn't relative,
    /// or climbs out of the folder with `..`, makes the skill one that
    /// can't be used; so does the files coming to more than
    /// [`MOST_EMBEDDED_SKILL`](caf_core::skill::MOST_EMBEDDED_SKILL). The
    /// same path given again replaces the file.
    #[must_use]
    pub fn file(mut self, path: impl Into<String>, bytes: impl Into<Cow<'static, [u8]>>) -> Self {
        let path = path.into();
        self.files.retain(|(each, _)| *each != path);
        self.files.push((path, bytes.into()));
        self
    }

    /// With the text file at `path` holding `text`: [`file`](Self::file),
    /// for `include_str!`.
    #[must_use]
    pub fn text(self, path: impl Into<String>, text: &'static str) -> Self {
        self.file(path, text.as_bytes())
    }
}

/// The skills a chat in `cwd` would have from `skills`, all of them, its
/// project's only if `trust_project`, as the tools driver reads them: for
/// an app's tests, to check its skills are found and can be used. Nothing
/// is written: embedded skills are read as they're given.
pub async fn try_skills(skills: &Skills, cwd: &Path, trust_project: bool) -> Vec<SkillInfo> {
    let _ = (skills, cwd, trust_project);
    todo!("CAF-27's build")
}

/// What loading the skill `name`, given `args`, for a chat in `cwd` with
/// `skills`, its project's only if `trust_project`, would come to, as the
/// tools driver loads it for the user's `/name`: for an app's tests, to
/// check what the agent would be given. Nothing is written: an embedded
/// skill's folder is named as it would be.
pub async fn load_skill(
    skills: &Skills,
    cwd: &Path,
    trust_project: bool,
    name: &str,
    args: &str,
) -> SkillLoad {
    let _ = (skills, cwd, trust_project, name, args);
    todo!("CAF-27's build")
}
