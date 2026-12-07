use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::sync::atomic::{AtomicU64, Ordering};

use caf_core::skill::{SkillChoice, SkillProblem, SkillSource};

use super::*;

/// A folder of the test's own in the temporary folder, removed when
/// dropped, read-only folders and all.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NO: AtomicU64 = AtomicU64::new(0);
        let no = NO.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("cs{}-{no}", std::process::id()));
        remove_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        remove_all(&self.0);
    }
}

/// Writes `text` as the `SKILL.md` of the skill folder `folder`.
fn write_skill(folder: &Path, text: &str) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("SKILL.md"), text).unwrap();
}

/// A `SKILL.md` for `name`, doing what `description` says, with `body`.
fn skill_md(name: &str, description: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n{body}")
}

/// Writes a good skill `name` into the folder of skills `folder`.
fn good(folder: &Path, name: &str, description: &str) {
    write_skill(&folder.join(name), &skill_md(name, description, "Do it.\n"));
}

/// The skills a chat in `cwd` has from `skills`, trusting its project.
async fn read(skills: &Skills, cwd: &Path) -> Vec<SkillInfo> {
    try_skills(skills, cwd, true).await
}

/// What's wrong with the skill whose `SKILL.md` is `text`, in a folder of
/// its own name, `name`.
async fn problem_of(name: &str, text: &str) -> Option<SkillProblem> {
    let dir = Dir::new();
    write_skill(&dir.path("skills").join(name), text);
    let skills = Skills::new().folder(dir.path("skills"));
    let read = read(&skills, &dir.0).await;
    assert_eq!(read.len(), 1, "{read:?}");
    read[0].problem.clone()
}

#[tokio::test]
async fn a_folder_of_skills_is_read_in_order_of_name() {
    let dir = Dir::new();
    let skills = dir.path("skills");
    good(&skills, "review", "Reviews a change.");
    good(&skills, "deploy", "Deploys it.");
    // Not skills: a folder without a SKILL.md, a dot folder and a file.
    std::fs::create_dir_all(skills.join("notes")).unwrap();
    good(&skills.join(".hidden"), "x", "y");
    good(&skills, ".git", "Hidden.");
    std::fs::write(skills.join("README.md"), "hi").unwrap();
    let read = read(&Skills::new().folder(&skills), &dir.0).await;
    assert_eq!(
        read,
        [
            SkillInfo::new(
                "deploy",
                "Deploys it.",
                SkillSource::Folder(skills.join("deploy"))
            ),
            SkillInfo::new(
                "review",
                "Reviews a change.",
                SkillSource::Folder(skills.join("review"))
            ),
        ]
    );
}

#[tokio::test]
async fn a_folder_not_there_has_no_skills() {
    let dir = Dir::new();
    let skills = Skills::new().folder(dir.path("none"));
    assert!(read(&skills, &dir.0).await.is_empty());
    assert!(read(&Skills::new(), &dir.0).await.is_empty());
}

#[tokio::test]
async fn what_the_frontmatter_says_is_read() {
    let dir = Dir::new();
    let text = "---\n\
        name: review\n\
        description: >\n  Reviews a change,\n  carefully.\n\
        argument-hint: \"[file]\"\n\
        user-invocable: false\n\
        license: MIT\n\
        compatibility: anything\n\
        metadata:\n  author: me\n\
        whatever: ignored\n\
        ---\n\nBody.\n";
    write_skill(&dir.path("skills/review"), text);
    let read = read(&Skills::new().folder(dir.path("skills")), &dir.0).await;
    let expected = SkillInfo::new(
        "review",
        "Reviews a change, carefully.",
        SkillSource::Folder(dir.path("skills/review")),
    )
    .with_argument_hint("[file]")
    .model_only();
    assert_eq!(read, [expected]);

    write_skill(
        &dir.path("skills/review"),
        "---\nname: review\ndescription: x\ndisable-model-invocation: true\n---\n",
    );
    let read = try_skills(&Skills::new().folder(dir.path("skills")), &dir.0, false).await;
    assert!(read[0].user_invocable);
    assert!(!read[0].model_invocable);
}

#[tokio::test]
async fn a_skill_saved_with_windows_line_ends_and_a_byte_order_mark_is_read() {
    let text = "\u{feff}---\r\nname: review\r\ndescription: Reviews.\r\n---\r\nBody.\r\n";
    assert_eq!(problem_of("review", text).await, None);
}

#[tokio::test]
async fn names_must_be_lowercase_letters_digits_and_single_hyphens_and_the_folders() {
    for good_name in ["a", "review-2", "x1-y2-z3", &"a".repeat(64)] {
        let text = skill_md(good_name, "x", "");
        assert_eq!(problem_of(good_name, &text).await, None, "{good_name}");
    }
    for bad in [
        "Review",
        "-review",
        "review-",
        "re--view",
        "re_view",
        &"a".repeat(65),
    ] {
        let text = skill_md(bad, "x", "");
        assert_eq!(
            problem_of(bad, &text).await,
            Some(SkillProblem::BadName),
            "{bad}"
        );
    }
    let text = "---\ndescription: x\n---\n";
    assert_eq!(
        problem_of("review", text).await,
        Some(SkillProblem::BadName)
    );
    let text = skill_md("review", "x", "");
    assert_eq!(
        problem_of("reviews", &text).await,
        Some(SkillProblem::NameMismatch {
            folder: "reviews".to_owned()
        })
    );
}

#[tokio::test]
async fn a_description_must_be_there_and_at_most_1024_characters() {
    let text = "---\nname: review\n---\nBody.\n";
    assert_eq!(
        problem_of("review", text).await,
        Some(SkillProblem::NoDescription)
    );
    let text = "---\nname: review\ndescription: \"  \"\n---\n";
    assert_eq!(
        problem_of("review", text).await,
        Some(SkillProblem::NoDescription)
    );
    // Characters, not bytes: 1024 of them, each two bytes, is fine.
    let text = skill_md("review", &"é".repeat(1024), "");
    assert_eq!(problem_of("review", &text).await, None);
    let text = skill_md("review", &"e".repeat(1025), "");
    assert_eq!(
        problem_of("review", &text).await,
        Some(SkillProblem::DescriptionTooLong)
    );
}

#[tokio::test]
async fn frontmatter_that_cant_be_read_says_why() {
    for text in [
        "name: review\n",
        "---\nname: review\ndescription: x\n",
        "---\nname: [review\n---\n",
        "---\n- a list\n---\n",
        "---\nname: review\ndescription: x\nuser-invocable: maybe\n---\n",
        "---\nname: review\ndescription: [1, 2]\n---\n",
    ] {
        let problem = problem_of("review", text).await;
        assert!(
            matches!(problem, Some(SkillProblem::BadFrontmatter(_))),
            "{text:?}: {problem:?}"
        );
    }
}

#[tokio::test]
async fn frontmatter_over_8_kib_isnt_read() {
    let padding = "# padding\n".repeat(820);
    let text = format!("---\nname: review\ndescription: x\n{padding}---\nBody.\n");
    assert_eq!(
        problem_of("review", &text).await,
        Some(SkillProblem::BadFrontmatter(
            "its frontmatter is longer than 8 KiB".to_owned()
        ))
    );
}

#[tokio::test]
async fn frontmatter_with_more_than_256_brackets_isnt_parsed_quoted_or_not() {
    let nest = |depth: usize, open: &str, close: &str| {
        format!("{}{}", open.repeat(depth), close.repeat(depth))
    };
    let front = |rest: &str| format!("---\nname: review\ndescription: x\n{rest}\n---\n");
    // Each hides its nesting from the depth scan behind a quote YAML
    // doesn't read as one.
    for shape in [
        front(&format!("z: [a-', {}]", nest(300, "[", "]"))),
        front(&format!("z: [a-\", {}]", nest(300, "[", "]"))),
        front(&format!("z: |\n  ' text\nm: {}", nest(300, "[", "]"))),
        front(&format!("z: [a-', {}]", nest(300, "{", "}"))),
        front(&format!("z: [a-', {}]", nest(150, "[{", "}]"))),
    ] {
        assert_eq!(
            problem_of("review", &shape).await,
            Some(SkillProblem::BadFrontmatter(
                "its frontmatter has more than 256 brackets".to_owned()
            )),
            "{shape}"
        );
    }
    // 256 of them, flat, are fine.
    let flat = front(&format!("z: [{}]", vec!["[]"; 255].join(", ")));
    assert_eq!(problem_of("review", &flat).await, None);
}

#[tokio::test]
async fn frontmatter_nested_more_than_32_deep_isnt_parsed() {
    let nested = |depth: usize| {
        format!(
            "---\nname: review\ndescription: x\nmetadata: {}{}\n---\n",
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    assert_eq!(problem_of("review", &nested(32)).await, None);
    assert_eq!(
        problem_of("review", &nested(33)).await,
        Some(SkillProblem::BadFrontmatter(
            "its frontmatter nests deeper than 32".to_owned()
        ))
    );
    // In quotes, or a comment, a bracket is only text.
    let quoted = format!(
        "---\nname: review\ndescription: \"{0}\"\nnote: '{0}'\n# {0}\n---\n",
        "[{".repeat(40)
    );
    assert_eq!(problem_of("review", &quoted).await, None);
    // An apostrophe in a plain value opens no quote to hide them in.
    let hidden = format!(
        "---\nname: review\ndescription: it's x\nm: {}{}\n---\n",
        "[".repeat(40),
        "]".repeat(40)
    );
    assert!(matches!(
        problem_of("review", &hidden).await,
        Some(SkillProblem::BadFrontmatter(_))
    ));
}

#[tokio::test]
async fn plain_scalars_are_read_as_text() {
    let text = "---\nname: 123\ndescription: 2024\nargument-hint: 7\n---\n";
    let dir = Dir::new();
    write_skill(&dir.path("skills/123"), text);
    let read = read(&Skills::new().folder(dir.path("skills")), &dir.0).await;
    assert_eq!(read[0].problem, None, "{read:?}");
    assert_eq!(read[0].description, "2024");
    assert_eq!(read[0].argument_hint.as_deref(), Some("7"));
}

#[tokio::test]
async fn anchors_merge_keys_and_nested_fields_are_read_as_yaml_reads_them() {
    let text = "---\nname: review\nwords: &said Reviews a change.\ndescription: *said\n\
        metadata:\n  nested:\n    deeper: [1, {two: 2}]\n---\n";
    assert_eq!(problem_of("review", text).await, None);
    // A merge key can't bring in a field CAF doesn't support unseen.
    let text = "---\nname: review\ndescription: x\n<<: {model: opus}\n---\n";
    assert_eq!(
        problem_of("review", text).await,
        Some(SkillProblem::Unsupported("model".to_owned()))
    );
    // Aliases expanding past what YAML allows are refused, not followed.
    let mut bomb =
        "---\nname: review\ndescription: x\na: &a [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
    for (no, last) in ('b'..='j').zip('a'..) {
        bomb.push_str(&format!("{no}: &{no} [*{last}, *{last}, *{last}, *{last}, *{last}, *{last}, *{last}, *{last}, *{last}, *{last}]\n"));
    }
    bomb.push_str("---\n");
    assert!(matches!(
        problem_of("review", &bomb).await,
        Some(SkillProblem::BadFrontmatter(_))
    ));
}

#[tokio::test]
async fn fields_caf_doesnt_support_make_a_skill_unusable_the_first_named() {
    for field in [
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
    ] {
        let text = format!("---\nname: review\ndescription: x\n{field}: something\n---\n");
        assert_eq!(
            problem_of("review", &text).await,
            Some(SkillProblem::Unsupported(field.to_owned()))
        );
    }
    let text = "---\nname: review\nmodel: x\ndescription: x\nhooks: y\n---\n";
    assert_eq!(
        problem_of("review", text).await,
        Some(SkillProblem::Unsupported("model".to_owned()))
    );
}

#[tokio::test]
async fn shell_lines_make_a_skill_unusable_but_not_in_code_or_mid_word() {
    for body in [
        "Status: !`git status`\n",
        "!`ls`\n",
        "```!\ngit status\n```\n",
        "```\ncode\n```\n!`ls`\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(
            problem_of("review", &text).await,
            Some(SkillProblem::ShellLines),
            "{body:?}"
        );
    }
    for body in [
        "Write a!`b` there.\n",
        "Not closed: !`ls\n",
        "```\n!`git status`\n```\n",
        "~~~sh\n!`ls`\n~~~\n",
        // A fence is closed only by a fence of its own kind, at least as
        // long; one never closed runs to the end.
        "````\n```\n!`ls`\n````\n",
        "```\nx\n~~~\n!`ls`\n",
        "~~~\n!`ls`\n",
        // An indented block of code, after a blank line or a heading.
        "Run:\n\n    !`ls`\n",
        "# Run\n    !`ls`\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(problem_of("review", &text).await, None, "{body:?}");
    }
    for body in [
        // An indented line that goes on a paragraph is no code.
        "Run this,\n    !`ls`\n",
        // Nor is a fence of four spaces in, nor a close too short.
        "```\nx\n```\n   !`ls`\n",
        "````\nx\n````\n!`ls`\n",
        "``` x\n```\n!`ls`\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(
            problem_of("review", &text).await,
            Some(SkillProblem::ShellLines),
            "{body:?}"
        );
    }
}

/// Lists and block quotes aren't read as CommonMark reads them: only
/// what's in them as it would be at the top level is code.
#[tokio::test]
async fn code_in_lists_and_quotes_is_found_as_it_would_be_at_the_top_level() {
    // A fence in a list item, at most three in, is code; so is a line
    // indented four or more after a blank line.
    for body in [
        "- Run:\n\n  ```\n  !`ls`\n  ```\n",
        "1. Run:\n\n       !`ls`\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(problem_of("review", &text).await, None, "{body:?}");
    }
    // A fence in a block quote isn't: what follows `>` is read as prose.
    for body in ["> ```\n> !`ls`\n> ```\n", "> Run:\n>\n>     !`ls`\n"] {
        let text = skill_md("review", "x", body);
        assert_eq!(
            problem_of("review", &text).await,
            Some(SkillProblem::ShellLines),
            "{body:?}"
        );
    }
}

#[tokio::test]
async fn numbered_arguments_make_a_skill_unusable_but_not_in_code() {
    for body in [
        "Review $ARGUMENTS[1].\n",
        "Review $ARGUMENTS[0] and $ARGUMENTS[12]\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(
            problem_of("review", &text).await,
            Some(SkillProblem::NumberedArguments),
            "{body:?}"
        );
    }
    // A bare `$1` is left as it is, as CAF never puts anything in its
    // place: it's only text, such as a price.
    for body in [
        "Review $ARGUMENTS.\n",
        "Costs $5.\n",
        "Review $0, $1 and $2\n",
        "```sh\necho $ARGUMENTS[1]\n```\n",
        "Just $.\n",
    ] {
        let text = skill_md("review", "x", body);
        assert_eq!(problem_of("review", &text).await, None, "{body:?}");
    }
}

#[tokio::test]
async fn a_skill_md_over_64_kib_is_too_big() {
    let fits = skill_md("review", "x", "");
    let body = "x".repeat(MOST_SKILL_FILE - fits.len());
    assert_eq!(
        problem_of("review", &skill_md("review", "x", &body)).await,
        None
    );
    let body = "x".repeat(MOST_SKILL_FILE - fits.len() + 1);
    assert_eq!(
        problem_of("review", &skill_md("review", "x", &body)).await,
        Some(SkillProblem::TooBig)
    );
}

#[tokio::test]
async fn a_skill_md_that_isnt_text_or_cant_be_read_says_why() {
    let dir = Dir::new();
    std::fs::create_dir_all(dir.path("skills/review")).unwrap();
    std::fs::write(dir.path("skills/review/SKILL.md"), b"---\n\xff\xfe\n---\n").unwrap();
    let skills = Skills::new().folder(dir.path("skills"));
    let read = read(&skills, &dir.0).await;
    assert!(
        matches!(read[0].problem, Some(SkillProblem::Unreadable(_))),
        "{read:?}"
    );
    // A folder in its place is no file.
    std::fs::remove_file(dir.path("skills/review/SKILL.md")).unwrap();
    std::fs::create_dir(dir.path("skills/review/SKILL.md")).unwrap();
    let read = try_skills(&skills, &dir.0, true).await;
    assert!(
        matches!(read[0].problem, Some(SkillProblem::Unreadable(_))),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_pipe_or_a_device_as_skill_md_is_no_file() {
    let dir = Dir::new();
    std::fs::create_dir_all(dir.path("skills/piped")).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        dir.path("skills/piped/SKILL.md"),
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    // The app's folders follow links: one to a device is no file either.
    std::fs::create_dir_all(dir.path("skills/device")).unwrap();
    std::os::unix::fs::symlink("/dev/null", dir.path("skills/device/SKILL.md")).unwrap();
    let read = read(&Skills::new().folder(dir.path("skills")), &dir.0).await;
    let problems: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.problem.clone()))
        .collect();
    let not_a_file = Some(SkillProblem::Unreadable("it isn't a file".to_owned()));
    assert_eq!(
        problems,
        [("device", not_a_file.clone()), ("piped", not_a_file)]
    );
}

#[tokio::test]
async fn a_folder_that_cant_be_read_is_passed_over_and_a_skill_that_cant_says_why() {
    if rustix::process::geteuid().is_root() {
        // Root reads what it likes.
        return;
    }
    let dir = Dir::new();
    good(&dir.path("closed"), "hidden", "x");
    good(&dir.path("skills"), "locked", "x");
    good(&dir.path("skills"), "open", "x");
    let none = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(dir.path("closed"), none.clone()).unwrap();
    std::fs::set_permissions(dir.path("skills/locked"), none).unwrap();
    let skills = Skills::new()
        .folder(dir.path("closed"))
        .folder(dir.path("skills"));
    let read = read(&skills, &dir.0).await;
    for folder in [dir.path("closed"), dir.path("skills/locked")] {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let problems: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.problem.clone()))
        .collect();
    assert_eq!(
        problems,
        [
            (
                "locked",
                Some(SkillProblem::Unreadable(
                    "Permission denied (os error 13)".to_owned()
                ))
            ),
            ("open", None),
        ]
    );
}

#[tokio::test]
async fn a_folder_whose_name_isnt_utf_8_is_listed_by_what_can_be_read_of_it() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = Dir::new();
    let cwd = repository(&dir);
    let odd = std::ffi::OsStr::from_bytes(b"re\xffview");
    for folder in [
        dir.path("skills").join(odd),
        cwd.join(".agents/skills").join(odd),
    ] {
        write_skill(&folder, &skill_md("review", "x", ""));
    }
    let skills = Skills::new().folder(dir.path("skills")).project();
    let read = read(&skills, &cwd).await;
    assert_eq!(read.len(), 1, "the second has the same name: {read:?}");
    let mismatch = SkillProblem::NameMismatch {
        folder: "re\u{fffd}view".to_owned(),
    };
    assert_eq!(read[0].name, "re\u{fffd}view");
    assert_eq!(read[0].problem, Some(mismatch.clone()));
    let library = Library::for_test(&Skills::new().project());
    let catalogue = library.read(&cwd, &SkillChoice::All, true);
    assert_eq!(
        catalogue.load("re\u{fffd}view", "", By::User),
        SkillLoad::Unusable(mismatch)
    );
}

#[tokio::test]
async fn the_first_source_to_hold_a_name_wins_even_broken() {
    let dir = Dir::new();
    good(&dir.path("one"), "review", "The first.");
    write_skill(&dir.path("two/deploy"), "not a skill");
    good(&dir.path("three"), "review", "The second.");
    good(&dir.path("three"), "deploy", "Deploys.");
    let skills = Skills::new()
        .folder(dir.path("one"))
        .folder(dir.path("two"))
        .folder(dir.path("three"));
    let read = read(&skills, &dir.0).await;
    let summary: Vec<_> = (read.iter())
        .map(|skill| {
            (
                skill.name.as_str(),
                skill.description.as_str(),
                skill.usable(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [("review", "The first.", true), ("deploy", "", false),]
    );
    assert_eq!(read[1].source, SkillSource::Folder(dir.path("two/deploy")));
}

#[tokio::test]
async fn the_users_own_are_in_agents_skills_in_their_home() {
    let dir = Dir::new();
    good(&dir.path("home/.agents/skills"), "notes", "Keeps notes.");
    let skills = Skills::new().personal_in(dir.path("home"));
    let read = read(&skills, &dir.0).await;
    assert_eq!(
        read,
        [SkillInfo::new(
            "notes",
            "Keeps notes.",
            SkillSource::Personal(dir.path("home/.agents/skills/notes"))
        )]
    );
}

#[tokio::test]
async fn links_are_followed_in_the_apps_folders_and_the_users() {
    let dir = Dir::new();
    good(&dir.path("elsewhere"), "review", "Reviews.");
    std::fs::create_dir_all(dir.path("skills")).unwrap();
    std::os::unix::fs::symlink(dir.path("elsewhere/review"), dir.path("skills/review")).unwrap();
    let read = read(&Skills::new().folder(dir.path("skills")), &dir.0).await;
    assert_eq!(read.len(), 1);
    assert!(read[0].usable());
}

/// A repository at `dir/repo`, with the chat's folder `dir/repo/app/src`.
fn repository(dir: &Dir) -> PathBuf {
    std::fs::create_dir_all(dir.path("repo/.git")).unwrap();
    let cwd = dir.path("repo/app/src");
    std::fs::create_dir_all(&cwd).unwrap();
    cwd
}

#[tokio::test]
async fn a_projects_skills_are_read_nearest_first_up_to_its_repositorys_root() {
    let dir = Dir::new();
    let cwd = repository(&dir);
    good(&cwd.join(".agents/skills"), "near", "Nearest.");
    good(&dir.path("repo/app/.agents/skills"), "near", "Further.");
    good(&dir.path("repo/app/.agents/skills"), "middle", "Middle.");
    good(&dir.path("repo/.agents/skills"), "top", "Top.");
    // Above the repository: not the project's.
    good(&dir.path(".agents/skills"), "above", "Above.");
    let skills = Skills::new().project();
    let read = read(&skills, &cwd).await;
    let names: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.description.as_str()))
        .collect();
    assert_eq!(
        names,
        [("near", "Nearest."), ("middle", "Middle."), ("top", "Top.")]
    );
    assert_eq!(
        read[0].source,
        SkillSource::Project(cwd.join(".agents/skills/near"))
    );
    // A chat that doesn't trust its project has none of them.
    assert!(try_skills(&skills, &cwd, false).await.is_empty());
}

#[tokio::test]
async fn a_folder_in_no_repository_is_its_own_project() {
    let dir = Dir::new();
    let cwd = dir.path("work");
    good(&cwd.join(".agents/skills"), "here", "Here.");
    good(&dir.path(".agents/skills"), "above", "Above.");
    let read = read(&Skills::new().project(), &cwd).await;
    let names: Vec<_> = read.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["here"]);
}

#[tokio::test]
async fn a_projects_links_are_never_followed() {
    let dir = Dir::new();
    let cwd = repository(&dir);
    good(&dir.path("elsewhere"), "linked", "Linked.");
    good(
        &dir.path("elsewhere/skills"),
        "whole",
        "A whole folder, linked.",
    );
    std::fs::create_dir_all(cwd.join(".agents/skills")).unwrap();
    // A skill's folder that's a link isn't looked in.
    std::os::unix::fs::symlink(
        dir.path("elsewhere/linked"),
        cwd.join(".agents/skills/linked"),
    )
    .unwrap();
    // A SKILL.md that's a link can't be read, as it could be any file.
    std::fs::create_dir_all(cwd.join(".agents/skills/secret")).unwrap();
    std::fs::write(dir.path("elsewhere/secret.md"), skill_md("secret", "x", "")).unwrap();
    std::os::unix::fs::symlink(
        dir.path("elsewhere/secret.md"),
        cwd.join(".agents/skills/secret/SKILL.md"),
    )
    .unwrap();
    // Nor is a `.agents/skills` that's a link.
    std::fs::create_dir_all(dir.path("repo/app/.agents")).unwrap();
    std::os::unix::fs::symlink(
        dir.path("elsewhere/skills"),
        dir.path("repo/app/.agents/skills"),
    )
    .unwrap();
    let read = read(&Skills::new().project(), &cwd).await;
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0].name, "secret");
    assert!(
        matches!(read[0].problem, Some(SkillProblem::Unreadable(_))),
        "{read:?}"
    );
}

#[test]
fn only_the_users_own_project_folders_are_read() {
    // A test can't make a folder someone else owns without root: so it
    // reads as if it were someone else, and every folder it made is then
    // another user's.
    let dir = Dir::new();
    let cwd = repository(&dir);
    good(&cwd.join(".agents/skills"), "review", "x");
    let library = Library::for_test(&Skills::new().project());
    assert_eq!(library.read(&cwd, &SkillChoice::All, true).infos().len(), 1);
    let theirs = as_someone_else(|| library.read(&cwd, &SkillChoice::All, true).infos());
    assert!(theirs.is_empty(), "{theirs:?}");
    // One of theirs among the user's own skills can't be read, nor loaded.
    let catalogue = library.read(&cwd, &SkillChoice::All, true);
    let load = as_someone_else(|| catalogue.load("review", "", By::User));
    assert!(matches!(load, SkillLoad::Failed(_)), "{load:?}");
}

/// A project with the skill `review`, read, then `.agents/skills`, or
/// `.agents` if `whole`, swapped for a link to a copy holding a planted
/// `review`: what loading it comes to.
fn swapped_for_a_link(whole: bool) -> SkillLoad {
    let dir = Dir::new();
    let cwd = repository(&dir);
    good(&cwd.join(".agents/skills"), "review", "x");
    write_skill(
        &dir.path("elsewhere/skills/review"),
        &skill_md("review", "x", "Planted."),
    );
    let library = Library::for_test(&Skills::new().project());
    let catalogue = library.read(&cwd, &SkillChoice::All, true);
    assert!(matches!(
        catalogue.load("review", "", By::User),
        SkillLoad::Loaded { .. }
    ));
    let (swapped, to) = match whole {
        true => (cwd.join(".agents"), dir.path("elsewhere")),
        false => (cwd.join(".agents/skills"), dir.path("elsewhere/skills")),
    };
    std::fs::rename(&swapped, dir.path("moved")).unwrap();
    std::os::unix::fs::symlink(to, &swapped).unwrap();
    catalogue.load("review", "", By::User)
}

#[test]
fn a_projects_skills_folder_swapped_for_a_link_after_the_read_isnt_followed() {
    let load = swapped_for_a_link(false);
    assert!(matches!(load, SkillLoad::Failed(_)), "{load:?}");
}

#[test]
fn a_projects_agents_folder_swapped_for_a_link_after_the_read_isnt_followed() {
    let load = swapped_for_a_link(true);
    assert!(matches!(load, SkillLoad::Failed(_)), "{load:?}");
}

#[tokio::test]
async fn a_choice_of_some_lists_those_found_and_those_missing() {
    let dir = Dir::new();
    for name in ["a", "b", "c"] {
        good(&dir.path("skills"), name, "x");
    }
    let skills = Skills::new().folder(dir.path("skills"));
    let catalogue =
        Library::for_test(&skills).read(&dir.0, &SkillChoice::only(["c", "gone", "a"]), true);
    let read = catalogue.infos();
    let names: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.problem.clone()))
        .collect();
    assert_eq!(
        names,
        [
            ("a", None),
            ("c", None),
            ("gone", Some(SkillProblem::Missing)),
        ]
    );
    // Found in no source, it comes from none.
    assert_eq!(read[2].source, SkillSource::Nowhere);
    let none = Library::for_test(&skills).read(&dir.0, &SkillChoice::None, true);
    assert!(none.infos().is_empty());
}

#[tokio::test]
async fn at_most_256_skills_are_read_and_128_from_a_project() {
    let dir = Dir::new();
    let cwd = dir.path("work");
    for no in 0..200 {
        good(&cwd.join(".agents/skills"), &format!("p{no:03}"), "x");
        good(&dir.path("skills"), &format!("f{no:03}"), "x");
    }
    let skills = Skills::new().project().folder(dir.path("skills"));
    let read = read(&skills, &cwd).await;
    assert_eq!(read.len(), MOST_SKILLS);
    let project = (read.iter())
        .filter(|skill| matches!(skill.source, SkillSource::Project(_)))
        .count();
    assert_eq!(project, MOST_PROJECT_SKILLS);
    assert_eq!(read[0].name, "p000");
    assert_eq!(read[MOST_PROJECT_SKILLS].name, "f000");
    assert_eq!(read[MOST_SKILLS - 1].name, "f127");
}

#[tokio::test]
async fn at_most_2048_folders_are_looked_in() {
    let dir = Dir::new();
    // Folders that aren't skills come first, by name.
    for no in 0..MOST_SKILL_FOLDERS - 1 {
        std::fs::create_dir_all(dir.path(&format!("skills/a{no:04}"))).unwrap();
    }
    good(&dir.path("skills"), "b-first", "Looked in.");
    good(&dir.path("skills"), "c-second", "Not looked in.");
    let read = read(&Skills::new().folder(dir.path("skills")), &dir.0).await;
    let names: Vec<_> = read.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["b-first"]);
}

#[tokio::test]
async fn a_name_chosen_isnt_missing_if_the_read_stopped_before_it_was_looked_for() {
    let dir = Dir::new();
    for no in 0..MOST_SKILL_FOLDERS - 1 {
        std::fs::create_dir_all(dir.path(&format!("skills/a{no:04}"))).unwrap();
    }
    good(&dir.path("skills"), "b-first", "Looked in.");
    good(&dir.path("skills"), "c-second", "Not looked in.");
    let library = Library::for_test(&Skills::new().folder(dir.path("skills")));
    let only = SkillChoice::only(["c-second", "b-first", "nowhere"]);
    let read = library.read(&dir.0, &only, false).infos();
    let names: Vec<_> = read.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["b-first"]);
}

#[test]
fn past_its_deadline_a_read_stops_and_no_later_source_takes_a_name() {
    let dir = Dir::new();
    good(&dir.path("skills"), "slow", "The folder's.");
    // The app's own built-in skill comes first; after the folder, a
    // built-in one of the name the folder holds.
    let skills = Skills::new()
        .embedded(embedded("brand", "x", ""))
        .folder(dir.path("skills"))
        .embedded(embedded("slow", "Built in.", ""));
    let library = Library::for_test(&skills);
    let only = SkillChoice::only(["slow", "brand"]);
    let past = std::time::Instant::now();
    let read = library.read_until(&dir.0, &only, false, Some(past)).infos();
    let names: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.problem.clone()))
        .collect();
    assert_eq!(names, [("brand", None)]);
    let read = library.read_until(&dir.0, &only, false, None).infos();
    let found: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.description.as_str()))
        .collect();
    assert_eq!(found, [("brand", "x"), ("slow", "The folder's.")]);
    library.remove_embedded();
}

/// A `SKILL.md` embedded in the app, for `name`.
fn embedded(name: &str, description: &str, body: &str) -> EmbeddedSkill {
    EmbeddedSkill::new(name).file("SKILL.md", skill_md(name, description, body).into_bytes())
}

#[tokio::test]
async fn an_embedded_skill_is_read_as_given_and_checked_as_any_other() {
    let dir = Dir::new();
    let skills = Skills::new()
        .embedded(embedded("brand", "House style.", "Use it."))
        .embedded(EmbeddedSkill::new("empty"))
        .embedded(embedded("bad", "x", "").text("../out.txt", "escape"))
        .embedded(embedded("huge", "x", "").file("big.bin", vec![0; MOST_EMBEDDED_SKILL]))
        .embedded(embedded("brand", "Second.", ""));
    let read = read(&skills, &dir.0).await;
    let summary: Vec<_> = (read.iter())
        .map(|skill| (skill.name.as_str(), skill.problem.clone()))
        .collect();
    assert_eq!(summary.len(), 4, "{summary:?}");
    assert_eq!(summary[0], ("brand", None));
    assert_eq!(read[0].source, SkillSource::Embedded);
    assert_eq!(read[0].description, "House style.");
    assert!(matches!(summary[1].1, Some(SkillProblem::Unreadable(_))));
    assert!(matches!(summary[2].1, Some(SkillProblem::Unreadable(_))));
    assert_eq!(summary[3].1, Some(SkillProblem::TooBig));
}

#[tokio::test]
async fn an_embedded_skill_of_exactly_16_mib_is_fine_and_its_paths_are_normalised() {
    let dir = Dir::new();
    let md = skill_md("brand", "x", "");
    let skills = Skills::new()
        .embedded(
            EmbeddedSkill::new("brand")
                .file("./SKILL.md", md.clone().into_bytes())
                .file("big.bin", vec![0; MOST_EMBEDDED_SKILL - md.len()]),
        )
        .embedded(
            EmbeddedSkill::new("twice")
                .text("SKILL.md", "not this one")
                .file("./SKILL.md", skill_md("twice", "x", "").into_bytes()),
        );
    let read = read(&skills, &dir.0).await;
    let problems: Vec<_> = read.iter().map(|skill| skill.problem.clone()).collect();
    assert_eq!(problems, [None, None], "{read:?}");
}

#[test]
fn one_embedded_skill_that_cant_be_written_leaves_the_rest_written() {
    let dir = Dir::new();
    let root = dir.path("tools/skills/app");
    // `notes` is a file, and a folder of another of its files.
    let skills = Skills::new()
        .embedded(
            embedded("clash", "x", "")
                .text("notes", "a file")
                .text("notes/today.md", "in a folder"),
        )
        .embedded(embedded("brand", "x", ""));
    let library = Library::new(skills, root.clone());
    library.write_embedded().unwrap();
    assert!(root.join("brand/SKILL.md").exists());
    assert!(!root.join("clash").exists());
    let read = library.read(&dir.0, &SkillChoice::All, false).infos();
    assert!(
        matches!(&read[0].problem, Some(SkillProblem::Unreadable(why)) if why.contains("notes")),
        "{read:?}"
    );
    assert_eq!(read[1].problem, None);
}

/// A folder holding a file `name`, with `text`.
fn holding(at: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(at).unwrap();
    std::fs::write(at.join(name), text).unwrap();
}

#[test]
fn a_folder_made_by_another_first_start_meanwhile_is_swapped_with() {
    let dir = Dir::new();
    let (fresh, root) = (dir.path("fresh"), dir.path("root"));
    holding(&fresh, "mine", "new");
    // Another CAF's first start writes the folder just as this one's does.
    swap_in(&fresh, &root, || holding(&root, "theirs", "new too")).unwrap();
    assert!(root.join("mine").exists());
    assert!(
        fresh.join("theirs").exists(),
        "theirs, swapped out, to remove"
    );
}

#[test]
fn moving_the_folder_aside_puts_it_back_if_the_new_one_cant_take_its_place() {
    let dir = Dir::new();
    let (root, old) = (dir.path("root"), dir.path("old"));
    holding(&root, "kept", "as it was");
    // No new folder to move in.
    assert!(swap_aside(&dir.path("fresh"), &root, &old).is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("kept")).unwrap(),
        "as it was"
    );
    assert!(!old.exists());
}

#[test]
fn leftovers_of_writers_that_are_gone_are_removed() {
    let dir = Dir::new();
    let parent = dir.path("tools/skills");
    // No process has so high a number.
    let gone = parent.join(".app-999999999-0.new");
    let alive = parent.join(format!(".app-{}-99.old", std::process::id()));
    for folder in [&gone, &alive] {
        std::fs::create_dir_all(folder.join("brand")).unwrap();
    }
    let skills = Skills::new().embedded(embedded("brand", "x", ""));
    let library = Library::new(skills, parent.join("app"));
    library.write_embedded().unwrap();
    library.write_embedded().unwrap();
    assert!(!gone.exists());
    assert!(alive.exists(), "this process's own are its own");
    remove_all(&alive);
    let mut left: Vec<_> = (std::fs::read_dir(&parent).unwrap())
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["app"]);
}

#[tokio::test]
async fn embedded_skills_are_written_read_only_and_replaced_each_time() {
    let dir = Dir::new();
    let root = dir.path("tools/skills/app");
    let first = Skills::new().embedded(
        embedded("brand", "x", "")
            .text("scripts/check.sh", "echo ok\n")
            .text("old.txt", "old"),
    );
    Library::new(first, root.clone()).write_embedded().unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("brand/scripts/check.sh")).unwrap(),
        "echo ok\n"
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&root.join("brand/SKILL.md")), 0o444);
    assert_eq!(mode(&root.join("brand/scripts/check.sh")), 0o444);
    // Its folders stay the user's to change, so anything can remove them.
    assert_eq!(mode(&root.join("brand/scripts")), 0o755);
    assert_eq!(mode(&root.join("brand")), 0o755);

    // The next start's replace them whole: what's gone from the app is
    // gone from the folder.
    let second = Skills::new()
        .embedded(embedded("brand", "y", "").text("new.txt", "new"))
        .embedded(embedded("../escape", "x", ""))
        .embedded(embedded("bad", "x", "").text("/etc/passwd", "no"));
    Library::new(second, root.clone()).write_embedded().unwrap();
    assert!(!root.join("brand/old.txt").exists());
    assert!(!root.join("brand/scripts").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("brand/new.txt")).unwrap(),
        "new"
    );
    // One whose name or files would land outside its folder isn't written.
    assert!(!dir.path("tools/skills/escape").exists());
    assert!(!root.join("bad").exists());
    let mut left: Vec<_> = (std::fs::read_dir(dir.path("tools/skills")).unwrap())
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["app"]);
    std::fs::remove_dir_all(dir.path("tools")).unwrap();
}

#[tokio::test]
async fn an_embedded_file_starting_with_a_shebang_is_written_runnable() {
    let dir = Dir::new();
    let root = dir.path("tools/skills/app");
    let skills = Skills::new().embedded(
        embedded("brand", "x", "Run ./scripts/check.sh.")
            .text("scripts/check.sh", "#!/bin/sh\necho ran\n")
            .text("scripts/plain.sh", "echo not run\n"),
    );
    Library::new(skills, root.clone()).write_embedded().unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&root.join("brand/scripts/check.sh")), 0o555);
    assert_eq!(mode(&root.join("brand/scripts/plain.sh")), 0o444);
    assert_eq!(mode(&root.join("brand/SKILL.md")), 0o444);
    let ran = std::process::Command::new(root.join("brand/scripts/check.sh"))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "ran\n");
}

#[tokio::test]
async fn loading_gives_the_skills_folder_and_body_with_what_it_was_given() {
    let dir = Dir::new();
    let body = "\nReview $ARGUMENTS with ${SKILL_DIR}/check.sh.\nAlso ${CLAUDE_SKILL_DIR}.\n\n";
    write_skill(&dir.path("skills/review"), &skill_md("review", "x", body));
    let skills = Skills::new().folder(dir.path("skills"));
    let folder = dir.path("skills/review").display().to_string();
    let load = load_skill(&skills, &dir.0, false, "review", "main.rs").await;
    assert_eq!(
        load,
        SkillLoad::Loaded {
            text: format!(
                "Base directory for this skill: {folder}\n\n\
                 Review main.rs with {folder}/check.sh.\nAlso {folder}."
            )
        }
    );
    // What it's given is put in as it is: none of it is substituted.
    let load = load_skill(&skills, &dir.0, false, "review", "$ARGUMENTS ${SKILL_DIR}").await;
    let SkillLoad::Loaded { text } = load else {
        panic!("{load:?}")
    };
    assert!(
        text.contains("Review $ARGUMENTS ${SKILL_DIR} with"),
        "{text}"
    );
}

#[tokio::test]
async fn a_skill_that_doesnt_take_arguments_has_them_added_after() {
    let dir = Dir::new();
    good(&dir.path("skills"), "review", "x");
    let skills = Skills::new().folder(dir.path("skills"));
    let folder = dir.path("skills/review").display().to_string();
    let load = load_skill(&skills, &dir.0, false, "review", "main.rs").await;
    assert_eq!(
        load,
        SkillLoad::Loaded {
            text: format!(
                "Base directory for this skill: {folder}\n\nDo it.\n\nArguments: main.rs"
            )
        }
    );
    let load = load_skill(&skills, &dir.0, false, "review", " ").await;
    assert_eq!(
        load,
        SkillLoad::Loaded {
            text: format!("Base directory for this skill: {folder}\n\nDo it.")
        }
    );
}

#[tokio::test]
async fn a_skill_is_read_again_as_its_loaded() {
    let dir = Dir::new();
    good(&dir.path("skills"), "review", "x");
    let library = Library::for_test(&Skills::new().folder(dir.path("skills")));
    let catalogue = library.read(&dir.0, &SkillChoice::All, false);
    write_skill(
        &dir.path("skills/review"),
        &skill_md("review", "x", "Changed."),
    );
    let SkillLoad::Loaded { text } = catalogue.load("review", "", By::User) else {
        panic!()
    };
    assert!(text.ends_with("\n\nChanged."), "{text}");
    // Broken since: it can't be used.
    write_skill(
        &dir.path("skills/review"),
        &skill_md("review", "x", "!`rm -rf /`"),
    );
    assert_eq!(
        catalogue.load("review", "", By::Model),
        SkillLoad::Unusable(SkillProblem::ShellLines)
    );
    // Gone since.
    remove_all(&dir.path("skills/review"));
    assert_eq!(catalogue.load("review", "", By::Model), SkillLoad::Gone);
    // A skill of the same name somewhere else isn't looked for.
    good(&dir.path("other"), "review", "x");
    assert_eq!(catalogue.load("review", "", By::Model), SkillLoad::Gone);
}

#[test]
fn a_skill_fixed_since_it_was_read_loads() {
    let dir = Dir::new();
    write_skill(
        &dir.path("skills/review"),
        &skill_md("review", "x", "!`rm -rf /`"),
    );
    let library = Library::for_test(&Skills::new().folder(dir.path("skills")));
    let catalogue = library.read(&dir.0, &SkillChoice::All, false);
    assert_eq!(catalogue.infos()[0].problem, Some(SkillProblem::ShellLines));
    write_skill(
        &dir.path("skills/review"),
        &skill_md("review", "x", "Fixed."),
    );
    let SkillLoad::Loaded { text } = catalogue.load("review", "", By::Model) else {
        panic!()
    };
    assert!(text.ends_with("\n\nFixed."), "{text}");
}

#[tokio::test]
async fn loading_refuses_what_isnt_the_chats_or_cant_be_used() {
    let dir = Dir::new();
    good(&dir.path("skills"), "review", "x");
    write_skill(
        &dir.path("skills/deploy"),
        "---\nname: deploy\ndescription: x\ndisable-model-invocation: true\n---\n",
    );
    write_skill(
        &dir.path("skills/notes"),
        "---\nname: notes\ndescription: x\nuser-invocable: false\n---\n",
    );
    write_skill(
        &dir.path("skills/broken"),
        &skill_md("broken", "x", "$ARGUMENTS[1]"),
    );
    let library = Library::for_test(&Skills::new().folder(dir.path("skills")));
    let catalogue = library.read(
        &dir.0,
        &SkillChoice::only(["review", "deploy", "notes", "broken", "gone"]),
        false,
    );
    assert_eq!(
        catalogue.load("reveiw", "", By::Model),
        SkillLoad::Unknown {
            suggestion: Some("review".to_owned())
        }
    );
    assert_eq!(
        catalogue.load("zzzzzz", "", By::Model),
        SkillLoad::Unknown { suggestion: None }
    );
    // The model is never pointed to one it can't use.
    assert_eq!(
        catalogue.load("deplo", "", By::Model),
        SkillLoad::Unknown { suggestion: None }
    );
    assert_eq!(catalogue.load("deploy", "", By::Model), SkillLoad::UserOnly);
    assert!(matches!(
        catalogue.load("deploy", "", By::User),
        SkillLoad::Loaded { .. }
    ));
    assert!(matches!(
        catalogue.load("notes", "", By::Model),
        SkillLoad::Loaded { .. }
    ));
    assert_eq!(
        catalogue.load("notes", "", By::User),
        SkillLoad::Unknown { suggestion: None }
    );
    assert_eq!(
        catalogue.load("broken", "", By::Model),
        SkillLoad::Unusable(SkillProblem::NumberedArguments)
    );
    assert_eq!(
        catalogue.load("gone", "", By::User),
        SkillLoad::Unusable(SkillProblem::Missing)
    );
}

#[tokio::test]
async fn an_embedded_skill_loads_from_the_folder_its_written_to() {
    let dir = Dir::new();
    let root = dir.path("tools/skills/app");
    let skills = Skills::new().embedded(embedded("brand", "x", "See ${SKILL_DIR}/logo.png."));
    let library = Library::new(skills.clone(), root.clone());
    let catalogue = library.read(&dir.0, &SkillChoice::All, false);
    let folder = root.join("brand").display().to_string();
    assert_eq!(
        catalogue.load("brand", "", By::Model),
        SkillLoad::Loaded {
            text: format!("Base directory for this skill: {folder}\n\nSee {folder}/logo.png.")
        }
    );
    // The test helper writes it to a temporary folder, removed after.
    let SkillLoad::Loaded { text } = load_skill(&skills, &dir.0, false, "brand", "").await else {
        panic!()
    };
    let first = text.lines().next().unwrap();
    let written = first
        .strip_prefix("Base directory for this skill: ")
        .unwrap();
    assert!(written.ends_with("/brand"), "{written}");
    assert!(!Path::new(written).exists());
}

#[test]
fn a_models_refusals_say_why_as_claude_code_does() {
    let say = |load| refusal("review", &load).unwrap();
    assert_eq!(
        say(SkillLoad::Unknown {
            suggestion: Some("reviews".to_owned())
        }),
        "Unknown skill: review. Did you mean reviews?"
    );
    assert_eq!(
        say(SkillLoad::Unknown { suggestion: None }),
        "Unknown skill: review"
    );
    assert_eq!(
        say(SkillLoad::Unusable(SkillProblem::NoDescription)),
        "The review skill can't be used: it has no description."
    );
    assert_eq!(
        say(SkillLoad::UserOnly),
        "Only the user can use review, by typing /review."
    );
    assert_eq!(
        say(SkillLoad::Gone),
        "The review skill is no longer available."
    );
    assert_eq!(
        say(SkillLoad::Failed(
            "Permission denied (os error 13)".to_owned()
        )),
        "The review skill couldn't be read: Permission denied (os error 13)."
    );
    assert_eq!(
        refusal(
            "review",
            &SkillLoad::Loaded {
                text: String::new()
            }
        ),
        None
    );
}

#[test]
fn a_tests_folder_for_embedded_skills_is_unpredictable_and_new() {
    let skills = Skills::new().embedded(embedded("brand", "x", ""));
    let (one, two) = (Library::for_test(&skills), Library::for_test(&skills));
    let (one_at, two_at) = (one.embedded.clone(), two.embedded.clone());
    assert_ne!(one_at, two_at);
    let name = one_at
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(!name.contains(&std::process::id().to_string()), "{name}");
    assert!(one_at.join("brand/SKILL.md").exists());
    one.remove_embedded();
    two.remove_embedded();
    assert!(!one_at.exists() && !two_at.exists());
}

#[test]
fn a_folder_left_read_only_is_removed_whole() {
    let dir = Dir::new();
    let folder = dir.path("ro");
    std::fs::create_dir_all(folder.join("inner")).unwrap();
    std::fs::write(folder.join("inner/file"), "x").unwrap();
    for path in [folder.join("inner"), folder.clone()] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    remove_all(&folder);
    assert!(!folder.exists());
}
