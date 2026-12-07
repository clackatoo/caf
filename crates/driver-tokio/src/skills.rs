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
//!   and nowhere else, so the agent gets it as it is now: changed, broken,
//!   fixed or gone since.
//! - **Only `$ARGUMENTS`, `${SKILL_DIR}` and `${CLAUDE_SKILL_DIR}` are put
//!   in.** A skill taking its arguments by number, `$ARGUMENTS[0]`, can't
//!   be used, as CAF doesn't split them; a bare `$1` is left as it is,
//!   only text, such as a price. Shell lines and numbered arguments in a
//!   block of code, fenced or indented, are only examples.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use caf_core::skill::{
    MOST_EMBEDDED_SKILL, MOST_PROJECT_SKILLS, MOST_SKILL_DESCRIPTION, MOST_SKILL_FILE,
    MOST_SKILL_FOLDERS, MOST_SKILL_NAME, MOST_SKILLS, SkillChoice, SkillInfo, SkillLoad,
    SkillProblem, SkillSource,
};
use rustix::fs::{CWD, Dir, FileType, Mode, OFlags, fstat, openat};
use rustix::io::Errno;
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
    /// `./scripts/check.sh`. The path is taken without its `.` parts, so
    /// `./SKILL.md` is `SKILL.md`, and the same path given again replaces
    /// the file. One that isn't relative, or climbs out of the folder with
    /// `..`, or is also the folder of another of its files, makes the skill
    /// one that can't be used, and it isn't written; so does the files
    /// coming to more than
    /// [`MOST_EMBEDDED_SKILL`](caf_core::skill::MOST_EMBEDDED_SKILL).
    #[must_use]
    pub fn file(mut self, path: impl Into<String>, bytes: impl Into<Cow<'static, [u8]>>) -> Self {
        let path = normal(path.into());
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
        if let Some(problem) = self.files_problem() {
            return Err(problem);
        }
        let Some((_, bytes)) = self.files.iter().find(|(path, _)| path == SKILL_MD) else {
            return Err(SkillProblem::Unreadable("it has none".to_owned()));
        };
        if bytes.len() > MOST_SKILL_FILE {
            return Err(SkillProblem::TooBig);
        }
        std::str::from_utf8(bytes).map_err(|_| not_text())
    }

    /// What's wrong with its files, as a whole, if anything: too big, a
    /// path outside its folder, or a file that's also a folder of others.
    fn files_problem(&self) -> Option<SkillProblem> {
        let size: usize = self.files.iter().map(|(_, bytes)| bytes.len()).sum();
        if size > MOST_EMBEDDED_SKILL {
            return Some(SkillProblem::TooBig);
        }
        if let Some((path, _)) = self.files.iter().find(|(path, _)| !within(path)) {
            return Some(SkillProblem::Unreadable(format!(
                "its file `{path}` isn't a path within its folder"
            )));
        }
        let holds = |folder: &str, path: &str| {
            path.len() > folder.len()
                && path.starts_with(folder)
                && path.as_bytes()[folder.len()] == b'/'
        };
        let clash = (self.files.iter())
            .find(|(folder, _)| self.files.iter().any(|(path, _)| holds(folder, path)));
        clash.map(|(path, _)| {
            SkillProblem::Unreadable(format!(
                "its file `{path}` is also the folder of another of its files"
            ))
        })
    }

    /// Whether it may be written: its name is one, so its folder is in
    /// the folder of embedded skills, and its files fit in it.
    fn writable(&self) -> bool {
        is_a_name(&self.name) && self.files_problem().is_none()
    }
}

/// The file a skill's folder holds.
const SKILL_MD: &str = "SKILL.md";

/// Whether `path` is a path within a folder: relative, never `..`, and
/// naming something, not the folder itself.
fn within(path: &str) -> bool {
    let path = Path::new(path);
    (path.components()).any(|part| matches!(part, Component::Normal(_)))
        && (path.components()).all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// `path` without its `.` parts and doubled `/`, if it's a path within a
/// folder; otherwise as it is, to be refused.
fn normal(path: String) -> String {
    if !within(&path) {
        return path;
    }
    let parts: Vec<_> = (Path::new(&path).components())
        .filter_map(|part| match part {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    parts.join("/")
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
    /// The temporary folder that's in, for an app's tests: removed after.
    scratch: Option<PathBuf>,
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
    /// In a folder on disk: one of the app's, or the user's own.
    Disk { folder: PathBuf },
    /// In a project's `.agents/skills`: opened again from the project's
    /// folder `top`, warily, as it was read, to load it.
    Project {
        top: PathBuf,
        /// Its folder's name, as it is on disk.
        name: OsString,
        /// Its folder.
        folder: PathBuf,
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
        Self {
            skills,
            embedded,
            scratch: None,
        }
    }

    /// `skills` for an app's tests ([`try_skills`], [`load_skill`]), its
    /// embedded skills, if it has any, written to a new folder of their
    /// own in the temporary folder, named at random, so nothing else can
    /// have put it there first.
    pub(crate) fn for_test(skills: &Skills) -> Self {
        let mut library = Self::new(skills.clone(), PathBuf::new());
        if library.embedded().next().is_none() {
            return library;
        }
        let scratch = match scratch_folder() {
            Ok(scratch) => scratch,
            Err(error) => {
                log::warn!(target: "caf", "the app's skills couldn't be written to a temporary folder: {error}");
                return library;
            }
        };
        library.embedded = scratch.join("skills");
        library.scratch = Some(scratch);
        if let Err(error) = library.write_embedded() {
            log::warn!(target: "caf", "the app's skills couldn't be written to {}: {error}", library.embedded.display());
        }
        library
    }

    /// Removes the temporary folder [`Library::for_test`] wrote its
    /// embedded skills to, if it did.
    fn remove_embedded(&self) {
        if let Some(scratch) = &self.scratch {
            remove_all(scratch);
        }
    }

    /// The skills built into the app, in order.
    fn embedded(&self) -> impl Iterator<Item = &Arc<EmbeddedSkill>> {
        (self.skills.sources.iter()).filter_map(|source| match source {
            Source::Embedded(skill) => Some(skill),
            _ => None,
        })
    }

    /// Whether it has skills built into the app.
    pub(crate) fn has_embedded(&self) -> bool {
        self.embedded().next().is_some()
    }

    /// The catalogue of a chat in `cwd` choosing `choice`, its project's
    /// skills only if `trust_project`, read whole. Blocks, reading
    /// folders.
    pub(crate) fn read(&self, cwd: &Path, choice: &SkillChoice, trust_project: bool) -> Catalogue {
        self.read_until(cwd, choice, trust_project, None)
    }

    /// [`Library::read`], stopping `by` then, if it's given: from then on,
    /// nothing more is taken, so what's been found is answered in time,
    /// and a project with folders slow to read can't cost the chat the
    /// skills found before it. Nor is a skill built into the app from a
    /// later source, as the source left unread may hold its name. One the
    /// chat chose by name that wasn't looked for isn't said to be
    /// missing.
    pub(crate) fn read_until(
        &self,
        cwd: &Path,
        choice: &SkillChoice,
        trust_project: bool,
        by: Option<Instant>,
    ) -> Catalogue {
        if *choice == SkillChoice::None {
            return Catalogue::default();
        }
        let mut walk = Walk {
            choice,
            skills: Vec::new(),
            names: HashSet::new(),
            folders: MOST_SKILL_FOLDERS,
            project: 0,
            by,
            cut: false,
            stopped: false,
        };
        for source in &self.skills.sources {
            if walk.found_all() || walk.stopped {
                break;
            }
            match source {
                Source::Embedded(skill) => walk.embedded(skill, &self.embedded),
                _ if walk.late() => break,
                Source::Folder(folder) => walk.folder(folder, Kind::Folder),
                Source::Personal(home) => {
                    if let Some(home) = home.clone().or_else(home_folder) {
                        walk.folder(&home.join(AGENTS_SKILLS), Kind::Personal);
                    }
                }
                Source::Project if trust_project => {
                    for folder in project_folders(cwd) {
                        if walk.late() {
                            break;
                        }
                        walk.project(&folder);
                    }
                }
                Source::Project => {}
            }
        }
        if walk.late() {
            log::warn!(target: "caf", "reading the skills of a chat in {} took too long: it has those found in time", cwd.display());
        }
        walk.done()
    }

    /// Writes the embedded skills to their folder, their files read-only,
    /// replacing what was there: through a new folder beside it, swapped
    /// with it whole, so it's never missing or half written. One whose
    /// name or files would land outside its folder, or which is too big,
    /// isn't written, and one that fails to be leaves the rest written.
    /// The new folders of writers that are gone, left behind, are removed
    /// first. Blocks.
    pub(crate) fn write_embedded(&self) -> io::Result<()> {
        let root = &self.embedded;
        let (Some(parent), Some(name)) = (root.parent(), root.file_name()) else {
            return Err(io::Error::other("it isn't a folder within another"));
        };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        let tag = format!(".{}-", name.to_string_lossy());
        sweep(parent, &tag);
        static NO: AtomicU64 = AtomicU64::new(0);
        let no = NO.fetch_add(1, Ordering::Relaxed);
        let fresh = parent.join(format!("{tag}{}-{no}.new", std::process::id()));
        remove_all(&fresh);
        if let Err(error) = self.write_to(&fresh) {
            remove_all(&fresh);
            return Err(error);
        }
        let swapped = match swap_in(&fresh, root, || {}) {
            // A file system that can't swap: moved aside, then replaced.
            Err(error) if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) => {
                let old = parent.join(format!("{tag}{}-{no}.old", std::process::id()));
                swap_aside(&fresh, root, &old)
            }
            swapped => swapped,
        };
        // What was there, swapped out, or what couldn't be swapped in.
        remove_all(&fresh);
        swapped
    }

    /// Writes the embedded skills that may be into the new `folder`, each
    /// on its own, then makes its folders everyone's to read.
    fn write_to(&self, folder: &Path) -> io::Result<()> {
        std::fs::DirBuilder::new().mode(0o700).create(folder)?;
        let mut written = HashSet::new();
        for skill in self.embedded() {
            // The first of a name is the one listed, written or not.
            if !written.insert(skill.name.as_str()) || !skill.writable() {
                continue;
            }
            let at = folder.join(&skill.name);
            if let Err(error) = write_skill(&at, skill) {
                log::warn!(target: "caf", "the app's skill {} couldn't be written to {}: {error}", skill.name, at.display());
                remove_all(&at);
            }
        }
        open_folders(folder)
    }
}

/// Swaps the folder `fresh` with `root`, whole, or moves it there if
/// `root` isn't there; `meanwhile` is what may happen between finding it
/// isn't and moving it, for tests.
fn swap_in(fresh: &Path, root: &Path, meanwhile: impl FnOnce()) -> io::Result<()> {
    let exchange =
        || rustix::fs::renameat_with(CWD, fresh, CWD, root, rustix::fs::RenameFlags::EXCHANGE);
    match exchange() {
        Ok(()) => Ok(()),
        Err(Errno::NOENT) => {
            meanwhile();
            match std::fs::rename(fresh, root) {
                // Another CAF starting just then wrote it first: swapped
                // with, after all.
                Err(error)
                    if matches!(error.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) =>
                {
                    exchange().map_err(io::Error::from)
                }
                renamed => renamed,
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// Moves `root` aside to `old`, then `fresh` to `root`, then removes
/// `old`: for a file system that can't swap two folders. If `fresh` can't
/// take its place, `root` is put back as it was.
fn swap_aside(fresh: &Path, root: &Path, old: &Path) -> io::Result<()> {
    std::fs::rename(root, old)?;
    if let Err(error) = std::fs::rename(fresh, root) {
        if let Err(back) = std::fs::rename(old, root) {
            log::warn!(target: "caf", "the app's skills in {} couldn't be put back after failing to be replaced: {back}", root.display());
        }
        return Err(error);
    }
    remove_all(old);
    Ok(())
}

/// Writes `skill`'s files to `folder`, each read-only, and runnable too if
/// it's a script.
fn write_skill(folder: &Path, skill: &EmbeddedSkill) -> io::Result<()> {
    for (path, bytes) in &skill.files {
        let path = folder.join(path);
        if let Some(parent) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(bytes)?;
        // A script stays runnable, as a skill's instructions run it by its
        // path.
        let mode = if bytes.starts_with(b"#!") {
            0o555
        } else {
            0o444
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Removes the folders in `parent` named `tag`, a process's number, a
/// number and `.new` or `.old`, left by a writer of embedded skills whose
/// process has gone.
fn sweep(parent: &Path, tag: &str) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(rest) = (name.to_str()).and_then(|name| name.strip_prefix(tag)) else {
            continue;
        };
        let Some(rest) = (rest.strip_suffix(".new")).or_else(|| rest.strip_suffix(".old")) else {
            continue;
        };
        let Some((process, no)) = rest.split_once('-') else {
            continue;
        };
        let (Ok(process), true) = (process.parse::<i32>(), no.parse::<u64>().is_ok()) else {
            continue;
        };
        if process == i32::try_from(std::process::id()).unwrap_or(0) {
            continue;
        }
        let gone = rustix::process::Pid::from_raw(process)
            .is_some_and(|pid| rustix::process::test_kill_process(pid) == Err(Errno::SRCH));
        if gone {
            remove_all(&entry.path());
        }
    }
}

/// A new folder, only the user's, in the temporary folder, named at
/// random: never one that's there already.
fn scratch_folder() -> io::Result<PathBuf> {
    let mut random = [0; 12];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let folder = std::env::temp_dir().join(format!("caf-skills-{name}"));
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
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

/// The most entries read from one folder of skills, before they're sorted
/// by name: past it, the rest are left unread, and which are read depends
/// on the order the disk lists them in. Four times the folders that may
/// be looked in, so files and dot folders among them rarely matter.
const MOST_ENTRIES: usize = 4 * MOST_SKILL_FOLDERS;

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
    /// When to stop looking in folders, if ever.
    by: Option<Instant>,
    /// Whether anything was left unread, past a limit or the deadline: if
    /// so, a skill the chat chose that wasn't found may be there yet.
    cut: bool,
    /// Whether it stopped, past the deadline or with no more folders to
    /// look in: no later source is taken from, as one left unread may
    /// hold its names.
    stopped: bool,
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

    /// Whether every skill the chat chose by name is found, so nothing
    /// more need be looked at.
    fn found_all(&self) -> bool {
        match self.choice {
            SkillChoice::Only(names) => names.iter().all(|name| self.names.contains(name)),
            _ => false,
        }
    }

    /// Whether it's past its deadline: if so, nothing more is read.
    fn late(&mut self) -> bool {
        let late = self.by.is_some_and(|by| Instant::now() >= by);
        self.cut |= late;
        self.stopped |= late;
        late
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

    /// Takes the skills in `folder`, of `kind`: one of the app's, or the
    /// user's own.
    fn folder(&mut self, folder: &Path, kind: Kind) {
        match open_folder(folder) {
            Ok(opened) => self.entries(&opened, folder, kind, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!(target: "caf", "the skills in {} couldn't be read: {error}", folder.display());
            }
        }
    }

    /// Takes the skills in the project's `folder`'s `.agents/skills`, if
    /// both it and `.agents` are folders of their own, not links, and the
    /// user's own: each opened from the one before, so none can be
    /// swapped for a link on the way.
    fn project(&mut self, folder: &Path) {
        let Ok(top) = open_folder(folder) else {
            return;
        };
        let Ok(agents) = warily(&top, OsStr::new(".agents")) else {
            return;
        };
        let Ok(skills) = warily(&agents, OsStr::new("skills")) else {
            return;
        };
        self.entries(
            &skills,
            &folder.join(AGENTS_SKILLS),
            Kind::Project,
            Some(folder),
        );
    }

    /// Takes the skills in the folder `opened`, which is `folder`, of
    /// `kind`, in order of their names; for a project's, `top` is the
    /// project's folder it's in.
    fn entries(&mut self, opened: &OwnedFd, folder: &Path, kind: Kind, top: Option<&Path>) {
        let listed = match Dir::read_from(opened) {
            Ok(listed) => listed,
            Err(error) => {
                log::warn!(target: "caf", "the skills in {} couldn't be read: {}", folder.display(), io::Error::from(error));
                return;
            }
        };
        let mut entries = Vec::new();
        for entry in listed {
            let Ok(entry) = entry else {
                break;
            };
            let name = entry.file_name().to_bytes();
            // Dot folders are for whatever keeps the folder, not skills.
            if name.starts_with(b".") {
                continue;
            }
            if entries.len() == MOST_ENTRIES {
                log::warn!(target: "caf", "the skills in {} are too many: only {MOST_ENTRIES} of what's in it are read", folder.display());
                self.cut = true;
                break;
            }
            entries.push((OsStr::from_bytes(name).to_owned(), entry.file_type()));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let project = kind == Kind::Project;
        for (name, file_type) in entries {
            let full = self.skills.len() >= MOST_SKILLS
                || (project && self.project >= MOST_PROJECT_SKILLS)
                || self.folders == 0;
            if full || self.late() {
                self.cut = true;
                self.stopped |= self.folders == 0;
                return;
            }
            if self.found_all() {
                return;
            }
            // Only folders are skills; and a project's links are never
            // followed.
            let skip = match file_type {
                FileType::Directory | FileType::Unknown => false,
                FileType::Symlink => project,
                _ => true,
            };
            if skip {
                continue;
            }
            let opened = match project {
                true => warily(opened, &name),
                false => (openat(opened, &name, FOLDER, Mode::empty())).map_err(Wary::from),
            };
            if matches!(opened, Err(Wary::Absent | Wary::NotAFolder)) {
                continue;
            }
            self.folders -= 1;
            let shown = name.to_string_lossy().into_owned();
            if !self.wants(&shown) {
                continue;
            }
            let path = folder.join(&name);
            let source = match kind {
                Kind::Folder => SkillSource::Folder(path.clone()),
                Kind::Personal => SkillSource::Personal(path.clone()),
                Kind::Project => SkillSource::Project(path.clone()),
            };
            let read = match opened {
                Ok(skill) => read_skill_md(&skill, project),
                Err(Wary::Theirs) => Err(Unread::Problem(theirs())),
                Err(Wary::Failed(error)) => Err(Unread::Problem(unreadable(&error))),
                Err(Wary::Absent | Wary::NotAFolder) => continue,
            };
            let info = match read {
                Ok(text) => check(&text, &shown).info(&shown, source),
                Err(Unread::Absent) => continue,
                Err(Unread::Problem(problem)) => {
                    SkillInfo::new(&shown, "", source).with_problem(problem)
                }
            };
            if project {
                self.project += 1;
            }
            let at = match top {
                Some(top) => At::Project {
                    top: top.to_owned(),
                    name,
                    folder: path,
                },
                None => At::Disk { folder: path },
            };
            self.take(info, Some(at));
        }
    }

    /// The catalogue: what was taken, then, if nothing was left unread,
    /// each skill the chat chose by name that was found nowhere, as
    /// missing.
    fn done(mut self) -> Catalogue {
        if let (SkillChoice::Only(names), false) = (self.choice, self.cut) {
            for name in names {
                if !self.names.contains(name) {
                    let info = SkillInfo::new(name, "", SkillSource::Nowhere)
                        .with_problem(SkillProblem::Missing);
                    self.take(info, None);
                }
            }
        }
        Catalogue {
            skills: self.skills,
        }
    }
}

/// How a folder is opened: for reading what's in it, and never kept by a
/// program run.
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

/// Opens the folder at `path`, links and all.
fn open_folder(path: &Path) -> io::Result<OwnedFd> {
    openat(CWD, path, FOLDER, Mode::empty()).map_err(io::Error::from)
}

/// Why a folder of a project's wasn't opened.
enum Wary {
    /// It isn't there.
    Absent,
    /// It isn't a folder of its own: a link, or a file.
    NotAFolder,
    /// It's someone else's.
    Theirs,
    /// Opening it failed.
    Failed(io::Error),
}

impl From<Errno> for Wary {
    fn from(error: Errno) -> Self {
        match error {
            Errno::NOENT => Self::Absent,
            Errno::LOOP | Errno::NOTDIR => Self::NotAFolder,
            error => Self::Failed(error.into()),
        }
    }
}

/// Opens the folder `name` in the folder `opened`, as a project's is
/// opened: never through a link, and only if it's the user's own.
fn warily(opened: &OwnedFd, name: &OsStr) -> Result<OwnedFd, Wary> {
    let folder = openat(opened, name, FOLDER | OFlags::NOFOLLOW, Mode::empty())?;
    if fstat(&folder)?.st_uid != user() {
        return Err(Wary::Theirs);
    }
    Ok(folder)
}

/// Why a `SKILL.md` wasn't read.
enum Unread {
    /// There's none.
    Absent,
    /// There is, but it can't be used.
    Problem(SkillProblem),
}

/// Why something couldn't be read, from the error that said so.
fn unreadable(error: &io::Error) -> SkillProblem {
    SkillProblem::Unreadable(error.to_string())
}

/// Why something someone else owns isn't read.
fn theirs() -> SkillProblem {
    SkillProblem::Unreadable("it belongs to another user".to_owned())
}

/// Reads the `SKILL.md` in the skill's folder `opened`, warily if it's a
/// `project`'s: never through a link, and only if it's the user's own.
/// Something other than a file in its place, such as a pipe, is refused
/// without waiting on it.
fn read_skill_md(opened: &OwnedFd, project: bool) -> Result<String, Unread> {
    let mut flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    if project {
        flags |= OFlags::NOFOLLOW;
    }
    let file = match openat(opened, SKILL_MD, flags, Mode::empty()) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Err(Unread::Absent),
        Err(Errno::LOOP) if project => {
            return Err(Unread::Problem(SkillProblem::Unreadable(
                "it's a link, which a project's skill can't have".to_owned(),
            )));
        }
        Err(error) => return Err(Unread::Problem(unreadable(&error.into()))),
    };
    let stat = fstat(&file).map_err(|error| Unread::Problem(unreadable(&error.into())))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(Unread::Problem(SkillProblem::Unreadable(
            "it isn't a file".to_owned(),
        )));
    }
    if project && stat.st_uid != user() {
        return Err(Unread::Problem(theirs()));
    }
    let mut bytes = Vec::new();
    let most = MOST_SKILL_FILE as u64;
    (File::from(file).take(most + 1).read_to_end(&mut bytes))
        .map_err(|error| Unread::Problem(unreadable(&error)))?;
    if bytes.len() > MOST_SKILL_FILE {
        return Err(Unread::Problem(SkillProblem::TooBig));
    }
    String::from_utf8(bytes).map_err(|_| Unread::Problem(not_text()))
}

/// The user whose folders a project's skills must be in: this process's.
fn user() -> u32 {
    #[cfg(test)]
    if let Some(user) = SOMEONE_ELSE.with(std::cell::Cell::get) {
        return user;
    }
    rustix::process::geteuid().as_raw()
}

#[cfg(test)]
thread_local! {
    /// Who [`user`] is, for a test reading as someone else.
    static SOMEONE_ELSE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Does `work` on this thread as if this process were another user's.
#[cfg(test)]
fn as_someone_else<T>(work: impl FnOnce() -> T) -> T {
    SOMEONE_ELSE.set(Some(rustix::process::geteuid().as_raw().wrapping_add(1)));
    let done = work();
    SOMEONE_ELSE.set(None);
    done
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

/// The most a `SKILL.md`'s frontmatter may be, in bytes.
const MOST_FRONTMATTER: usize = 8 << 10;

/// The most `[` and `{` a `SKILL.md`'s frontmatter may hold, in quotes or
/// not: so however its quotes are read, it can't nest deeper than this.
const MOST_BRACKETS: usize = 256;

/// The deepest a `SKILL.md`'s frontmatter may nest lists and sets of
/// fields written inline, in `[` and `{`.
const MOST_NESTING: usize = 32;

/// How deep YAML `front` nests lists and sets of fields written inline:
/// its `[` and `{`, not those in quotes or a comment.
fn deepest(front: &str) -> usize {
    let (mut depth, mut deepest) = (0_usize, 0);
    // The quote it's in, if it's in one.
    let mut quote: Option<char> = None;
    // The last character, and the last that wasn't space: a quote opens
    // only where a value may start, and a comment only after space.
    let (mut last, mut last_seen) = ('\n', '\n');
    let mut characters = front.chars().peekable();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some('"'), '\\') => {
                characters.next();
            }
            (Some(open), character) if character == open => {
                // `''` in single quotes is a quote.
                if open == '\'' && characters.peek() == Some(&'\'') {
                    characters.next();
                } else {
                    quote = None;
                }
            }
            (Some(_), _) => {}
            (None, '"' | '\'') if matches!(last_seen, ':' | '-' | '[' | '{' | ',' | '?' | '\n') => {
                quote = Some(character);
            }
            (None, '#') if last.is_whitespace() => {
                while characters.next_if(|next| *next != '\n').is_some() {}
            }
            (None, '[' | '{') => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            (None, ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        last = character;
        if character == '\n' || !character.is_whitespace() {
            last_seen = character;
        }
    }
    deepest
}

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
    // Read only so much YAML, so reading it can't take long.
    if front.len() > MOST_FRONTMATTER {
        checked.problem = Some(SkillProblem::BadFrontmatter(format!(
            "its frontmatter is longer than {} KiB",
            MOST_FRONTMATTER >> 10
        )));
        return checked;
    }
    // Nor YAML nested so deep that parsing it would take long: counting
    // every bracket, which no quote can hide, then how deep they nest.
    let brackets = front
        .bytes()
        .filter(|byte| matches!(byte, b'[' | b'{'))
        .count();
    if brackets > MOST_BRACKETS {
        checked.problem = Some(SkillProblem::BadFrontmatter(format!(
            "its frontmatter has more than {MOST_BRACKETS} brackets"
        )));
        return checked;
    }
    if deepest(front) > MOST_NESTING {
        checked.problem = Some(SkillProblem::BadFrontmatter(format!(
            "its frontmatter nests deeper than {MOST_NESTING}"
        )));
        return checked;
    }
    checked.problem = frontmatter(front, folder, &mut checked)
        .err()
        .or_else(|| body_problem(&checked.body));
    checked
}

/// Reads the frontmatter `front` of the `SKILL.md` in the folder named
/// `folder` into `checked`, or says what's wrong with it.
fn frontmatter(front: &str, folder: &str, checked: &mut Checked) -> Result<(), SkillProblem> {
    let bad = |why: String| SkillProblem::BadFrontmatter(why);
    let mut read: Value = serde_yaml_ng::from_str(front).map_err(|error| bad(error.to_string()))?;
    // Fields merged in with `<<` are its fields as much as any other.
    read.apply_merge().map_err(|error| bad(error.to_string()))?;
    let fields = match read {
        Value::Mapping(fields) => fields,
        Value::Null => serde_yaml_ng::Mapping::new(),
        _ => return Err(bad("it isn't a set of fields".to_owned())),
    };
    // A plain number or flag where text goes is read as text: the number
    // as YAML reads it, so `1.50` is `1.5`.
    let text = |field: &str| match fields.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::Bool(flag)) => Ok(Some(flag.to_string())),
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
    let Ok(Some(name)) = text("name") else {
        return Err(SkillProblem::BadName);
    };
    if !is_a_name(&name) {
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
/// CAF never runs, or arguments taken by number (`$ARGUMENTS[0]`), which
/// it doesn't split. What's in a block of code, fenced or indented, is
/// only an example, so it's passed over. A bare `$1` is left as it is:
/// CAF never puts anything in its place, so it's only text, such as a
/// price.
///
/// Blocks of code are found as CommonMark finds them at the top level
/// only: lists and block quotes aren't read as containers. A fence or
/// indented code in a list item is found as it would be at the top level,
/// so one at most three in, or four or more after a blank line, is code;
/// in a block quote, what follows `>` is never code.
fn body_problem(body: &str) -> Option<SkillProblem> {
    // The fence the block of code it's in began with, if it's in one: its
    // character, and how many.
    let mut fence: Option<(char, usize)> = None;
    // Whether the line before went on a paragraph, which an indented line
    // goes on rather than starting a block of code.
    let mut paragraph = false;
    let mut numbered = false;
    for line in body.lines() {
        let (indent, rest) = indented(line);
        if let Some((mark, most)) = fence {
            if indent < 4 && closes(rest, mark, most) {
                fence = None;
            }
            continue;
        }
        if rest.is_empty() {
            paragraph = false;
            continue;
        }
        if indent >= 4 && !paragraph {
            continue;
        }
        if indent < 4
            && let Some((mark, most, info)) = opens(rest)
        {
            if mark == '`' && info.starts_with('!') {
                return Some(SkillProblem::ShellLines);
            }
            fence = Some((mark, most));
            paragraph = false;
            continue;
        }
        // A heading is a line of its own.
        paragraph = !heading(rest);
        if runs_a_command(line) {
            return Some(SkillProblem::ShellLines);
        }
        numbered |= by_number(line);
    }
    numbered.then_some(SkillProblem::NumberedArguments)
}

/// How far in `line` begins, in columns, a tab taking it to the next
/// multiple of four, and what follows.
fn indented(line: &str) -> (usize, &str) {
    let mut columns = 0;
    for (at, character) in line.char_indices() {
        match character {
            ' ' => columns += 1,
            '\t' => columns += 4 - columns % 4,
            _ => return (columns, &line[at..]),
        }
    }
    (columns, "")
}

/// The fence `line` opens a block of code with, if it does: its
/// character, how many, and what follows.
fn opens(line: &str) -> Option<(char, usize, &str)> {
    let mark = line
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let most = line.chars().take_while(|each| *each == mark).count();
    let info = &line[most..];
    // A backtick in what follows a fence of backticks makes it none.
    (most >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, most, info))
}

/// Whether `line` closes a block of code opened by `most` of `mark`: at
/// least as many of the same character, and nothing else but space.
fn closes(line: &str, mark: char, most: usize) -> bool {
    let run = line.chars().take_while(|each| *each == mark).count();
    run >= most && line[run..].trim().is_empty()
}

/// Whether `line` is a heading: one to six `#`, then a space or nothing.
fn heading(line: &str) -> bool {
    let marks = line.chars().take_while(|each| *each == '#').count();
    (1..=6).contains(&marks) && line[marks..].chars().next().is_none_or(|next| next == ' ')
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

/// Whether `line` takes an argument by number: `$ARGUMENTS[0]`.
fn by_number(line: &str) -> bool {
    line.match_indices("$ARGUMENTS[").any(|(at, found)| {
        let rest = &line[at + found.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with(']')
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
    /// where it was found, and nowhere else, and judged as it is now,
    /// which may not be as it was read: changed, broken, fixed or gone
    /// since. A skill only the model may use is no skill to the user.
    /// Blocks.
    pub(crate) fn load(&self, name: &str, args: &str, by: By) -> SkillLoad {
        let Some(found) = self.skills.iter().find(|found| found.info.name == name) else {
            return SkillLoad::Unknown {
                suggestion: self.suggestion(name, by),
            };
        };
        let (text, folder) = match &found.at {
            None => {
                let problem = found.info.problem.clone();
                return SkillLoad::Unusable(problem.unwrap_or(SkillProblem::Missing));
            }
            Some(At::Disk { folder }) => {
                let opened = match open_folder(folder) {
                    Ok(opened) => opened,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        return SkillLoad::Gone;
                    }
                    Err(error) => return SkillLoad::Failed(error.to_string()),
                };
                match fresh(read_skill_md(&opened, false)) {
                    Ok(text) => (Cow::Owned(text), folder),
                    Err(load) => return load,
                }
            }
            Some(At::Project { top, name, folder }) => {
                let opened = match reopen(top, name) {
                    Ok(opened) => opened,
                    Err(load) => return load,
                };
                match fresh(read_skill_md(&opened, true)) {
                    Ok(text) => (Cow::Owned(text), folder),
                    Err(load) => return load,
                }
            }
            Some(At::Embedded { skill, folder }) => match skill.skill_md() {
                Ok(text) => (Cow::Borrowed(text), folder),
                Err(problem) => return SkillLoad::Unusable(problem),
            },
        };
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

/// A `SKILL.md` read again to load it, or what that came to if it wasn't.
fn fresh(read: Result<String, Unread>) -> Result<String, SkillLoad> {
    read.map_err(|unread| match unread {
        Unread::Absent => SkillLoad::Gone,
        Unread::Problem(SkillProblem::Unreadable(why)) => SkillLoad::Failed(why),
        Unread::Problem(problem) => SkillLoad::Unusable(problem),
    })
}

/// Opens the folder of a project's skill `name` again, from the project's
/// folder `top`, as it was read: `.agents`, `skills`, then its own, each
/// from the one before, never through a link, and each the user's own.
fn reopen(top: &Path, name: &OsStr) -> Result<OwnedFd, SkillLoad> {
    let opened = match open_folder(top) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(SkillLoad::Gone),
        Err(error) => return Err(SkillLoad::Failed(error.to_string())),
    };
    let mut opened = opened;
    let mut shown = PathBuf::new();
    for part in [OsStr::new(".agents"), OsStr::new("skills"), name] {
        shown.push(part);
        opened = warily(&opened, part).map_err(|wary| match wary {
            Wary::Absent => SkillLoad::Gone,
            Wary::NotAFolder => SkillLoad::Failed(format!(
                "its project's {} isn't a folder of its own",
                shown.display()
            )),
            Wary::Theirs => SkillLoad::Failed(format!(
                "its project's {} belongs to another user",
                shown.display()
            )),
            Wary::Failed(error) => SkillLoad::Failed(error.to_string()),
        })?;
    }
    Ok(opened)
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
