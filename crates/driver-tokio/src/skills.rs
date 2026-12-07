//! Where the app's skills come from ([`Config::skills`](crate::Config::skills)),
//! and how the tools driver reads and loads them. See
//! [`caf_core::skill`] for what a skill is, and how the model and the user
//! use one.
//!
//! - **A chat's catalogue is read as its session opens,** off the driver's
//!   loop, from the sources in order: the first to hold a name has it,
//!   broken or not. Folders are looked in in order of their names, so
//!   what's found when there are too many doesn't depend on the order the
//!   disk lists them in.
//! - **A project's skills are read warily,** as anyone may have put them
//!   there: only for a chat that trusts its project, never through a
//!   link, and only from folders and files that are the user's own.
//! - **A skill is read again as it's loaded,** from where it was found
//!   and nowhere else, so the agent gets it as it is now: changed, broken
//!   or gone since.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::Metadata;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use caf_core::skill::{
    MOST_EMBEDDED_SKILL, MOST_PROJECT_SKILLS, MOST_SKILL_DESCRIPTION, MOST_SKILL_FILE,
    MOST_SKILL_FOLDERS, MOST_SKILL_NAME, MOST_SKILLS, SkillChoice, SkillInfo, SkillLoad,
    SkillProblem, SkillSource,
};
use serde_yaml_ng::Value;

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
enum Source {
    /// A skill built into the app.
    Embedded(Arc<EmbeddedSkill>),
    /// A folder of skill folders.
    Folder(PathBuf),
    /// The user's own, in `.agents/skills` in this home folder, or in
    /// `$HOME`'s if it's `None`.
    Personal(Option<PathBuf>),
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
        self.sources.push(Source::Embedded(Arc::new(skill)));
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
        self.sources.push(Source::Personal(None));
        self
    }

    /// With the skills in `home`'s `.agents/skills` next, listed as the
    /// user's own: [`personal`](Self::personal), with another home, for
    /// tests, so they never read the user's.
    #[doc(hidden)]
    #[must_use]
    pub fn personal_in(mut self, home: impl Into<PathBuf>) -> Self {
        self.sources.push(Source::Personal(Some(home.into())));
        self
    }

    /// With the chat's project's skills next, for a chat that trusts its
    /// project ([`OpenChat::trust_project`](caf_core::OpenChat::trust_project)):
    /// those in `.agents/skills` in the chat's folder and each folder
    /// above it, nearest first, up to the root of the git repository it's
    /// in, or only the chat's folder if it's in none. At most
    /// [`MOST_PROJECT_SKILLS`](caf_core::skill::MOST_PROJECT_SKILLS) of
    /// them. A chat that doesn't trust its project has none of them.
    ///
    /// As anyone may have put them there, they're read warily: a link,
    /// whether a `.agents/skills`, a skill's folder or its `SKILL.md`, is
    /// never followed, and only folders and files that are the user's own
    /// are read.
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
    /// `scripts/check.sh`, holding `bytes`. It's written read-only; one
    /// whose bytes start with `#!`, a script, is written runnable too, so
    /// the skill's instructions can run it by its path, such as
    /// `./scripts/check.sh`. A path that isn't relative,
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

    /// Its `SKILL.md`, as text, or why it can't be used: its files are
    /// checked whole first, as they're written whole.
    fn skill_md(&self) -> Result<&str, SkillProblem> {
        let size: usize = self.files.iter().map(|(_, bytes)| bytes.len()).sum();
        if size > MOST_EMBEDDED_SKILL {
            return Err(SkillProblem::TooBig);
        }
        if let Some((path, _)) = self.files.iter().find(|(path, _)| !within(path)) {
            return Err(SkillProblem::Unreadable(format!(
                "its file `{path}` isn't a path within its folder"
            )));
        }
        let Some((_, bytes)) = self.files.iter().find(|(path, _)| path == SKILL_MD) else {
            return Err(SkillProblem::Unreadable("it has none".to_owned()));
        };
        if bytes.len() > MOST_SKILL_FILE {
            return Err(SkillProblem::TooBig);
        }
        std::str::from_utf8(bytes).map_err(|_| not_text())
    }

    /// Whether it may be written: its name is one, so its folder is in
    /// the folder of embedded skills, and its files are each within it,
    /// and not too big.
    fn writable(&self) -> bool {
        is_a_name(&self.name)
            && self.files.iter().all(|(path, _)| within(path))
            && self
                .files
                .iter()
                .map(|(_, bytes)| bytes.len())
                .sum::<usize>()
                <= MOST_EMBEDDED_SKILL
    }
}

/// The file a skill's folder holds.
const SKILL_MD: &str = "SKILL.md";

/// Whether `path` is a path within a folder: relative, and never `..`.
fn within(path: &str) -> bool {
    let path = Path::new(path);
    path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// Why a `SKILL.md` that isn't UTF-8 can't be read.
fn not_text() -> SkillProblem {
    SkillProblem::Unreadable("it isn't UTF-8 text".to_owned())
}

/// The skills a chat in `cwd` would have from `skills`, all of them, its
/// project's only if `trust_project`, as the tools driver reads them: for
/// an app's tests, to check its skills are found and can be used. Its
/// embedded skills are written to a temporary folder of their own, as
/// CAF writes them as it starts, which is removed before this returns.
pub async fn try_skills(skills: &Skills, cwd: &Path, trust_project: bool) -> Vec<SkillInfo> {
    let (skills, cwd) = (skills.clone(), cwd.to_owned());
    on_a_thread(move || {
        let library = Library::for_test(&skills);
        let infos = (library.read(&cwd, &SkillChoice::All, trust_project)).infos();
        library.remove_embedded();
        infos
    })
    .await
}

/// What loading the skill `name`, given `args`, for a chat in `cwd` with
/// `skills`, its project's only if `trust_project`, would come to, as the
/// tools driver loads it for the user's `/name`: for an app's tests, to
/// check what the agent would be given. Its embedded skills are written to
/// a temporary folder of their own, as CAF writes them as it starts, which
/// is removed before this returns: the text names it all the same.
pub async fn load_skill(
    skills: &Skills,
    cwd: &Path,
    trust_project: bool,
    name: &str,
    args: &str,
) -> SkillLoad {
    let (skills, cwd) = (skills.clone(), cwd.to_owned());
    let (name, args) = (name.to_owned(), args.to_owned());
    on_a_thread(move || {
        let library = Library::for_test(&skills);
        let catalogue = library.read(&cwd, &SkillChoice::All, trust_project);
        let load = catalogue.load(&name, &args, By::User);
        library.remove_embedded();
        load
    })
    .await
}

/// Runs `work` on a blocking thread, as reading folders blocks: a panic
/// in it is the caller's.
async fn on_a_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

/// The app's sources, and where its embedded skills are written: what
/// the tools driver reads each chat's catalogue from. Shared by the
/// driver and [`Caf::read_skills`](crate::Caf::read_skills).
#[derive(Debug)]
pub(crate) struct Library {
    skills: Skills,
    /// The folder each embedded skill's folder is written to.
    embedded: PathBuf,
}

/// Who's loading a skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The model, with Skill.
    Model,
    /// The user, with `/name`.
    User,
}

/// A chat's skills, as read: what each is, and where it was found, which
/// is where it's loaded from.
#[derive(Debug, Default)]
pub(crate) struct Catalogue {
    skills: Vec<Found>,
}

/// One of a chat's skills.
#[derive(Debug)]
struct Found {
    info: SkillInfo,
    /// Where it is: nowhere, for one [`SkillChoice::Only`] named that
    /// wasn't found.
    at: Option<At>,
}

/// Where a skill is, to load it from.
#[derive(Debug)]
enum At {
    /// In a folder on disk.
    Disk {
        folder: PathBuf,
        /// Whether it's the project's, so read warily.
        project: bool,
    },
    /// Built into the app: read as given, its folder named as it's
    /// written.
    Embedded {
        skill: Arc<EmbeddedSkill>,
        folder: PathBuf,
    },
}

impl Library {
    /// The app's `skills`, its embedded ones written to `embedded`.
    pub(crate) fn new(skills: Skills, embedded: PathBuf) -> Self {
        Self { skills, embedded }
    }

    /// `skills` for an app's tests ([`try_skills`], [`load_skill`]), its
    /// embedded skills written to a temporary folder of their own.
    pub(crate) fn for_test(skills: &Skills) -> Self {
        static NO: AtomicU64 = AtomicU64::new(0);
        let no = NO.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("caf-skills-{}-{no}", std::process::id()));
        let library = Self::new(skills.clone(), folder.join("skills"));
        if library.embedded().next().is_some()
            && let Err(error) = library.write_embedded()
        {
            log::warn!(target: "caf", "the app's skills couldn't be written to {}: {error}", folder.display());
        }
        library
    }

    /// Removes the temporary folder [`Library::for_test`] wrote its
    /// embedded skills to.
    fn remove_embedded(&self) {
        if let Some(folder) = self.embedded.parent() {
            remove_all(folder);
        }
    }

    /// The skills built into the app, in order.
    fn embedded(&self) -> impl Iterator<Item = &Arc<EmbeddedSkill>> {
        (self.skills.sources.iter()).filter_map(|source| match source {
            Source::Embedded(skill) => Some(skill),
            _ => None,
        })
    }

    /// The catalogue of a chat in `cwd` choosing `choice`, its project's
    /// skills only if `trust_project`. Blocks, reading folders.
    pub(crate) fn read(&self, cwd: &Path, choice: &SkillChoice, trust_project: bool) -> Catalogue {
        if *choice == SkillChoice::None {
            return Catalogue::default();
        }
        let mut walk = Walk {
            choice,
            skills: Vec::new(),
            names: HashSet::new(),
            folders: MOST_SKILL_FOLDERS,
            project: 0,
        };
        for source in &self.skills.sources {
            match source {
                Source::Embedded(skill) => walk.embedded(skill, &self.embedded),
                Source::Folder(folder) => walk.folder(folder, Kind::Folder),
                Source::Personal(home) => {
                    if let Some(home) = home.clone().or_else(home_folder) {
                        walk.folder(&home.join(AGENTS_SKILLS), Kind::Personal);
                    }
                }
                Source::Project if trust_project => {
                    for folder in project_folders(cwd) {
                        walk.project(&folder);
                    }
                }
                Source::Project => {}
            }
        }
        walk.done()
    }

    /// Writes the embedded skills to their folder, their files read-only,
    /// replacing what was there: through a new folder beside it, swapped
    /// in whole.
    /// One whose name or files would land outside its folder, or which
    /// is too big, isn't written. Blocks.
    pub(crate) fn write_embedded(&self) -> io::Result<()> {
        let root = &self.embedded;
        let (Some(parent), Some(name)) = (root.parent(), root.file_name()) else {
            return Err(io::Error::other("it isn't a folder within another"));
        };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        static NO: AtomicU64 = AtomicU64::new(0);
        let no = NO.fetch_add(1, Ordering::Relaxed);
        let tag = format!(".{}-{}-{no}", name.to_string_lossy(), std::process::id());
        let (fresh, old) = (
            parent.join(format!("{tag}.new")),
            parent.join(format!("{tag}.old")),
        );
        remove_all(&fresh);
        if let Err(error) = self.write_to(&fresh) {
            remove_all(&fresh);
            return Err(error);
        }
        match std::fs::rename(root, &old) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                remove_all(&fresh);
                return Err(error);
            }
        }
        let swapped = std::fs::rename(&fresh, root);
        remove_all(&old);
        if swapped.is_err() {
            remove_all(&fresh);
        }
        swapped
    }

    /// Writes the embedded skills that may be into the new `folder`, then
    /// makes it all read-only.
    fn write_to(&self, folder: &Path) -> io::Result<()> {
        std::fs::DirBuilder::new().mode(0o700).create(folder)?;
        let mut written = HashSet::new();
        for skill in self.embedded() {
            // The first of a name is the one listed.
            if !skill.writable() || !written.insert(skill.name.as_str()) {
                continue;
            }
            for (path, bytes) in &skill.files {
                let path = folder.join(&skill.name).join(path);
                if let Some(parent) = path.parent() {
                    std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(parent)?;
                }
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&path)?
                    .write_all(bytes)?;
                // A script stays runnable, as a skill's instructions run
                // it by its path.
                let mode = if bytes.starts_with(b"#!") {
                    0o555
                } else {
                    0o444
                };
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))?;
            }
        }
        open_folders(folder)
    }
}

/// Where the user's own skills are in their home folder, and a project's
/// in each of its folders.
const AGENTS_SKILLS: &str = ".agents/skills";

/// The user's home folder, from `$HOME`, if it's absolute.
fn home_folder() -> Option<PathBuf> {
    (std::env::var_os("HOME").map(PathBuf::from)).filter(|home| home.is_absolute())
}

/// The folders of the project of a chat in `cwd`, nearest first: `cwd`
/// and each above it up to the root of the git repository it's in, or
/// `cwd` alone if it's in none.
fn project_folders(cwd: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for folder in cwd.ancestors() {
        if folder.as_os_str().is_empty() {
            break;
        }
        folders.push(folder.to_owned());
        if std::fs::symlink_metadata(folder.join(".git")).is_ok() {
            return folders;
        }
    }
    vec![cwd.to_owned()]
}

/// The source a skill that's nowhere is listed with: one
/// [`SkillChoice::Only`] named that no source holds.
fn nowhere() -> SkillSource {
    // CAF-27's core adds a source of its own for it.
    SkillSource::Embedded
}

/// A read of a chat's skills, under way.
struct Walk<'a> {
    choice: &'a SkillChoice,
    skills: Vec<Found>,
    /// The names taken.
    names: HashSet<String>,
    /// How many more folders may be looked in.
    folders: usize,
    /// How many skills were taken from the project.
    project: usize,
}

/// What kind of folder of skills is being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// One of the app's.
    Folder,
    /// The user's own.
    Personal,
    /// The project's: read warily.
    Project,
}

impl Walk<'_> {
    /// Whether a skill `name` is taken, if one is found: if there's room,
    /// the name is free and the chat chose it.
    fn wants(&self, name: &str) -> bool {
        if self.skills.len() >= MOST_SKILLS || self.names.contains(name) {
            return false;
        }
        match self.choice {
            SkillChoice::Only(names) => names.iter().any(|each| each == name),
            _ => true,
        }
    }

    fn take(&mut self, info: SkillInfo, at: Option<At>) {
        self.names.insert(info.name.clone());
        self.skills.push(Found { info, at });
    }

    /// Takes `skill`, built into the app, its folder in `root`.
    fn embedded(&mut self, skill: &Arc<EmbeddedSkill>, root: &Path) {
        if !self.wants(&skill.name) {
            return;
        }
        let info = match skill.skill_md() {
            Ok(text) => check(text, &skill.name).info(&skill.name, SkillSource::Embedded),
            Err(problem) => {
                SkillInfo::new(&skill.name, "", SkillSource::Embedded).with_problem(problem)
            }
        };
        let at = At::Embedded {
            skill: Arc::clone(skill),
            folder: root.join(&skill.name),
        };
        self.take(info, Some(at));
    }

    /// Takes the skills in the project's `folder`'s `.agents/skills`, if
    /// both it and `.agents` are real folders, and the user's own.
    fn project(&mut self, folder: &Path) {
        let agents = folder.join(".agents");
        let skills = agents.join("skills");
        let private = [&agents, &skills].iter().all(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && owned(&meta))
        });
        if private {
            self.folder(&skills, Kind::Project);
        }
    }

    /// Takes the skills in `folder`, of `kind`, in order of their names.
    fn folder(&mut self, folder: &Path, kind: Kind) {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                log::warn!(target: "caf", "the skills in {} couldn't be read: {error}", folder.display());
                return;
            }
        };
        let mut entries: Vec<_> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                Some((entry.file_name(), entry.file_type().ok()?))
            })
            .collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let project = kind == Kind::Project;
        for (name, file_type) in entries {
            let full = self.skills.len() >= MOST_SKILLS
                || (project && self.project >= MOST_PROJECT_SKILLS);
            if self.folders == 0 || full {
                return;
            }
            // Dot folders are for whatever keeps the folder, not skills.
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = folder.join(&name);
            // A project's links are never followed.
            let linked = || !project && path.metadata().is_ok_and(|meta| meta.is_dir());
            if !(file_type.is_dir() || file_type.is_symlink() && linked()) {
                continue;
            }
            self.folders -= 1;
            let name = name.to_string_lossy().into_owned();
            if !self.wants(&name) {
                continue;
            }
            let source = match kind {
                Kind::Folder => SkillSource::Folder(path.clone()),
                Kind::Personal => SkillSource::Personal(path.clone()),
                Kind::Project => SkillSource::Project(path.clone()),
            };
            let info = match read_skill_md(&path, project) {
                Ok(text) => check(&text, &name).info(&name, source),
                Err(Unread::Absent) => continue,
                Err(Unread::Problem(problem)) => {
                    SkillInfo::new(&name, "", source).with_problem(problem)
                }
            };
            if project {
                self.project += 1;
            }
            let at = At::Disk {
                folder: path,
                project,
            };
            self.take(info, Some(at));
        }
    }

    /// The catalogue: what was taken, then, of those the chat chose by
    /// name, each found nowhere, as missing.
    fn done(mut self) -> Catalogue {
        if let SkillChoice::Only(names) = self.choice {
            for name in names {
                if !self.names.contains(name) {
                    let info =
                        SkillInfo::new(name, "", nowhere()).with_problem(SkillProblem::Missing);
                    self.take(info, None);
                }
            }
        }
        Catalogue {
            skills: self.skills,
        }
    }
}

/// Why a `SKILL.md` wasn't read.
enum Unread {
    /// There's none.
    Absent,
    /// There is, but it can't be used.
    Problem(SkillProblem),
}

/// Reads the `SKILL.md` in `folder`, warily if it's the `project`'s:
/// never through a link, and only if it and its folder are the user's
/// own.
fn read_skill_md(folder: &Path, project: bool) -> Result<String, Unread> {
    let unreadable = |why: String| Unread::Problem(SkillProblem::Unreadable(why));
    let theirs = || unreadable("it belongs to another user".to_owned());
    if project {
        match std::fs::symlink_metadata(folder) {
            Ok(meta) if meta.is_dir() && owned(&meta) => {}
            Ok(meta) if meta.is_dir() => return Err(theirs()),
            Ok(_) => return Err(unreadable("its folder is a link".to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Unread::Absent),
            Err(error) => return Err(unreadable(error.to_string())),
        }
    }
    // Something other than a file in its place, such as a pipe, mustn't
    // hold up the open.
    let mut flags = libc::O_NONBLOCK;
    if project {
        flags |= libc::O_NOFOLLOW;
    }
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(folder.join(SKILL_MD));
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Unread::Absent),
        Err(error) if project && error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(unreadable(
                "it's a link, which a project's skill can't have".to_owned(),
            ));
        }
        Err(error) => return Err(unreadable(error.to_string())),
    };
    let meta = file
        .metadata()
        .map_err(|error| unreadable(error.to_string()))?;
    if !meta.is_file() {
        return Err(unreadable("it isn't a file".to_owned()));
    }
    if project && !owned(&meta) {
        return Err(theirs());
    }
    let mut bytes = Vec::new();
    let most = MOST_SKILL_FILE as u64;
    (file.take(most + 1).read_to_end(&mut bytes)).map_err(|error| unreadable(error.to_string()))?;
    if bytes.len() > MOST_SKILL_FILE {
        return Err(Unread::Problem(SkillProblem::TooBig));
    }
    String::from_utf8(bytes).map_err(|_| Unread::Problem(not_text()))
}

/// What a `SKILL.md` says, checked.
struct Checked {
    description: String,
    argument_hint: Option<String>,
    user_invocable: bool,
    model_invocable: bool,
    /// The Markdown after its frontmatter, its line ends `\n`, without
    /// the blank lines either side.
    body: String,
    problem: Option<SkillProblem>,
}

impl Checked {
    /// What's known of the skill `name`, from `source`.
    fn info(self, name: &str, source: SkillSource) -> SkillInfo {
        let mut info = SkillInfo::new(name, self.description, source);
        info.argument_hint = self.argument_hint;
        info.user_invocable = self.user_invocable;
        info.model_invocable = self.model_invocable;
        info.problem = self.problem;
        info
    }
}

/// The frontmatter fields CAF doesn't support: each asks for something
/// only the agent it was written for does.
const UNSUPPORTED: [&str; 10] = [
    "allowed-tools",
    "disallowed-tools",
    "model",
    "effort",
    "context",
    "agent",
    "hooks",
    "background",
    "shell",
    "paths",
];

/// Checks `text`, the `SKILL.md` in the folder named `folder`: what it
/// says, and the first thing found wrong with it, if anything is.
fn check(text: &str, folder: &str) -> Checked {
    let mut checked = Checked {
        description: String::new(),
        argument_hint: None,
        user_invocable: true,
        model_invocable: true,
        body: String::new(),
        problem: None,
    };
    let (front, body) = match split(text) {
        Ok(split) => split,
        Err(why) => {
            checked.problem = Some(SkillProblem::BadFrontmatter(why.to_owned()));
            return checked;
        }
    };
    let body = body.replace("\r\n", "\n");
    checked.body = body.trim_start_matches('\n').trim_end().to_owned();
    checked.problem = frontmatter(front, folder, &mut checked)
        .err()
        .or_else(|| body_problem(&checked.body));
    checked
}

/// Reads the frontmatter `front` of the `SKILL.md` in the folder named
/// `folder` into `checked`, or says what's wrong with it.
fn frontmatter(front: &str, folder: &str, checked: &mut Checked) -> Result<(), SkillProblem> {
    let bad = |why: String| SkillProblem::BadFrontmatter(why);
    let fields = match serde_yaml_ng::from_str(front).map_err(|error| bad(error.to_string()))? {
        Value::Mapping(fields) => fields,
        Value::Null => serde_yaml_ng::Mapping::new(),
        _ => return Err(bad("it isn't a set of fields".to_owned())),
    };
    let text = |field: &str| match fields.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(_) => Err(bad(format!("`{field}` must be text"))),
    };
    let flag = |field: &str, default| match fields.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(bad(format!("`{field}` must be true or false"))),
    };
    checked.description = text("description")?.unwrap_or_default();
    checked.argument_hint = text("argument-hint")?.filter(|hint| !hint.is_empty());
    checked.user_invocable = flag("user-invocable", true)?;
    checked.model_invocable = !flag("disable-model-invocation", false)?;
    let Some(Value::String(name)) = fields.get("name") else {
        return Err(SkillProblem::BadName);
    };
    if !is_a_name(name) {
        return Err(SkillProblem::BadName);
    }
    if name != folder {
        return Err(SkillProblem::NameMismatch {
            folder: folder.to_owned(),
        });
    }
    if checked.description.is_empty() {
        return Err(SkillProblem::NoDescription);
    }
    if checked.description.chars().count() > MOST_SKILL_DESCRIPTION {
        return Err(SkillProblem::DescriptionTooLong);
    }
    let unsupported =
        (fields.keys().filter_map(Value::as_str)).find(|key| UNSUPPORTED.contains(key));
    if let Some(field) = unsupported {
        return Err(SkillProblem::Unsupported(field.to_owned()));
    }
    Ok(())
}

/// Whether `name` is a skill's name: 1 to [`MOST_SKILL_NAME`] lowercase
/// letters, digits and hyphens, with no hyphen first, last or twice in a
/// row.
fn is_a_name(name: &str) -> bool {
    (1..=MOST_SKILL_NAME).contains(&name.len())
        && (name.bytes())
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

/// The YAML between `text`'s first two lines of `---`, and everything
/// after them, whatever saved it: with a byte-order mark, Windows line
/// ends, or space after a `---`.
fn split(text: &str) -> Result<(&str, &str), &'static str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().filter(|line| line.trim_end() == "---");
    let start = first.ok_or("it doesn't start with a line of `---`")?.len();
    let mut end = start;
    for line in lines {
        if line.trim_end() == "---" {
            return Ok((&text[start..end], &text[end + line.len()..]));
        }
        end += line.len();
    }
    Err("no line of `---` ends it")
}

/// What's wrong with a skill's `body`, if anything: shell lines, which
/// CAF never runs, or arguments taken by number, which it doesn't split.
/// What's in a fenced block of code is only an example.
fn body_problem(body: &str) -> Option<SkillProblem> {
    let mut fenced = false;
    let mut numbered = false;
    for line in body.lines() {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            if !fenced && start.starts_with("```!") {
                return Some(SkillProblem::ShellLines);
            }
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if runs_a_command(line) {
            return Some(SkillProblem::ShellLines);
        }
        numbered |= by_number(line);
    }
    numbered.then_some(SkillProblem::NumberedArguments)
}

/// Whether `line` has a shell command to run as it's loaded: `` !`cmd` ``
/// at its start or after a space.
fn runs_a_command(line: &str) -> bool {
    line.match_indices("!`").any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = &line[at + 2..];
        before.is_none_or(char::is_whitespace) && after.find('`').is_some_and(|end| end > 0)
    })
}

/// Whether `line` takes an argument by number: `$0`, or `$ARGUMENTS[0]`.
fn by_number(line: &str) -> bool {
    line.match_indices('$').any(|(at, _)| {
        let after = &line[at + 1..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let next = after[digits..].chars().next();
            return !next.is_some_and(|next| next.is_alphanumeric() || next == '_');
        }
        after.strip_prefix("ARGUMENTS[").is_some_and(|rest| {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits > 0 && rest[digits..].starts_with(']')
        })
    })
}

impl Catalogue {
    /// What each skill is, in order.
    pub(crate) fn infos(&self) -> Vec<SkillInfo> {
        self.skills.iter().map(|found| found.info.clone()).collect()
    }

    /// Whether it has no skills.
    pub(crate) fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    /// Loads the skill `name`, given `args`, for `by`: read again, from
    /// where it was found, and nowhere else. A skill only the model may
    /// use is no skill to the user. Blocks.
    pub(crate) fn load(&self, name: &str, args: &str, by: By) -> SkillLoad {
        let Some(found) = self.skills.iter().find(|found| found.info.name == name) else {
            return SkillLoad::Unknown {
                suggestion: self.suggestion(name, by),
            };
        };
        if let Some(refused) = refused_to(by, found.info.user_invocable, found.info.model_invocable)
        {
            return refused;
        }
        if let Some(problem) = &found.info.problem {
            return SkillLoad::Unusable(problem.clone());
        }
        let (text, folder) = match &found.at {
            None => return SkillLoad::Unusable(SkillProblem::Missing),
            Some(At::Disk { folder, project }) => match read_skill_md(folder, *project) {
                Ok(text) => (Cow::Owned(text), folder),
                Err(Unread::Absent) => return SkillLoad::Gone,
                Err(Unread::Problem(SkillProblem::Unreadable(why))) => {
                    return SkillLoad::Failed(why);
                }
                Err(Unread::Problem(problem)) => return SkillLoad::Unusable(problem),
            },
            Some(At::Embedded { skill, folder }) => match skill.skill_md() {
                Ok(text) => (Cow::Borrowed(text), folder),
                Err(problem) => return SkillLoad::Unusable(problem),
            },
        };
        // As it is now, which may not be as it was read.
        let checked = check(&text, name);
        if let Some(refused) = refused_to(by, checked.user_invocable, checked.model_invocable) {
            return refused;
        }
        if let Some(problem) = checked.problem {
            return SkillLoad::Unusable(problem);
        }
        SkillLoad::Loaded {
            text: expand(&checked.body, folder, args),
        }
    }

    /// The name of the skill `by` may use most like `name`, if one's
    /// close enough to be what was meant.
    fn suggestion(&self, name: &str, by: By) -> Option<String> {
        let most = (name.chars().count() / 3).max(2);
        (self.skills.iter())
            .map(|found| &found.info)
            .filter(|info| {
                info.usable() && refused_to(by, info.user_invocable, info.model_invocable).is_none()
            })
            .map(|info| (distance(name, &info.name), &info.name))
            .filter(|(distance, _)| *distance <= most)
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, name)| name.clone())
    }
}

/// What a skill `by` may not use comes to: one only the user may use is
/// refused the model, and one only the model may use is unknown to the
/// user.
fn refused_to(by: By, user_invocable: bool, model_invocable: bool) -> Option<SkillLoad> {
    match by {
        By::Model if !model_invocable => Some(SkillLoad::UserOnly),
        By::User if !user_invocable => Some(SkillLoad::Unknown { suggestion: None }),
        _ => None,
    }
}

/// How many characters must be added, removed or changed to make `a`
/// into `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, a) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(a != *b))
                .min(above + 1)
                .min(row[j] + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

/// What the agent is given of a skill whose body is `body`, in `folder`,
/// given `args`: "Base directory for this skill: ", the folder, a blank
/// line, and the body with `$ARGUMENTS` made `args` and `${SKILL_DIR}`
/// and `${CLAUDE_SKILL_DIR}` the folder; or, if it never says
/// `$ARGUMENTS`, with "Arguments: " and `args` after, if there are any.
/// What's put in is never itself substituted.
fn expand(body: &str, folder: &Path, args: &str) -> String {
    let folder = folder.display().to_string();
    let mut text = format!("Base directory for this skill: {folder}\n\n");
    let substitutions = [
        ("${SKILL_DIR}", folder.as_str()),
        ("${CLAUDE_SKILL_DIR}", folder.as_str()),
        ("$ARGUMENTS", args),
    ];
    let mut took_args = false;
    let mut rest = body;
    while let Some(at) = rest.find('$') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        match substitutions
            .iter()
            .find(|(name, _)| rest.starts_with(name))
        {
            Some((name, put)) => {
                text.push_str(put);
                rest = &rest[name.len()..];
                took_args |= *name == "$ARGUMENTS";
            }
            None => {
                text.push('$');
                rest = &rest[1..];
            }
        }
    }
    text.push_str(rest);
    if !took_args && !args.trim().is_empty() {
        text.push_str("\n\nArguments: ");
        text.push_str(args);
    }
    text
}

/// What the model is told of a call to Skill for `name` that came to
/// `load`, if it didn't load, as Claude Code words it.
pub(crate) fn refusal(name: &str, load: &SkillLoad) -> Option<String> {
    Some(match load {
        SkillLoad::Loaded { .. } => return None,
        SkillLoad::Unknown {
            suggestion: Some(like),
        } => format!("Unknown skill: {name}. Did you mean {like}?"),
        SkillLoad::Unknown { suggestion: None } => format!("Unknown skill: {name}"),
        SkillLoad::Unusable(problem) => {
            format!("The {name} skill can't be used: {}.", problem.words())
        }
        SkillLoad::UserOnly => format!("Only the user can use {name}, by typing /{name}."),
        SkillLoad::Gone => format!("The {name} skill is no longer available."),
        SkillLoad::Failed(why) => format!("The {name} skill couldn't be read: {why}."),
        _ => format!("The {name} skill couldn't be loaded."),
    })
}

/// Whether `meta` is the user's own.
fn owned(meta: &Metadata) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw()
}

/// Makes `folder`, and every folder in it, the user's to change and
/// everyone's to read (755), so anything can remove what's in them.
fn open_folders(folder: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            open_folders(&entry.path())?;
        }
    }
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755))
}

/// Removes `path`, whatever it is, a read-only folder included, if it's
/// there.
pub(crate) fn remove_all(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        writable(path);
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Makes `folder`, and each folder in it, the user's to change, so what's
/// in them can be removed.
fn writable(folder: &Path) {
    let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700));
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            writable(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
