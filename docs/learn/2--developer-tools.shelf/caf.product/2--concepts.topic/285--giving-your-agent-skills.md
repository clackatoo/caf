---
title: Giving Your Agent Skills
type: how
description: Give a chat's agent skills, instructions written down for it to read when it needs them, in the Agent Skills format. Where CAF finds them and in what order, choosing a chat's, trusting a project's, the format and what makes a skill unusable, what the model is told and the Skill tool, the user's /name, and checking your skills in a test.
related:
  - caf/concepts/cafs-own-tools
  - caf/concepts/serving-tools
  - caf/concepts/your-own-tools
  - caf/standard-interface/composer
  - caf/standard-interface/transcript
---

A **skill** is a set of instructions written down for the agent: how your
app wants a release cut, a report laid out, a file format read. The agent
is told what each skill is for, and reads one only when it needs it, so a
chat can have many without filling the agent's context. The user can run
one too, by starting a message with `/name`.

CAF reads skills in the [Agent Skills](https://agentskills.io) format, the
one Claude Code and other agents read: a folder holding a `SKILL.md`. It
reads them itself, and gives them to the agent with a tool of its own,
**Skill**, so a chat's skills are the same whichever agent it runs.

> [!NOTE]
> Skills are served with [CAF's own tools](~caf/concepts/cafs-own-tools),
> over the same connection, so they need serving on
> ([`Relay`](~caf/concepts/serving-tools#the-relay)) and, like the rest of
> CAF's tools, Linux.

## Giving CAF skills

Say where your skills are as CAF starts, in `Config::skills`:

```rust
let mut config = Config::new(host, agents);
config.tools.relay = Relay::ThisProgram;
config.skills = Skills::new()
    .embedded(
        EmbeddedSkill::new("house-style")
            .text("SKILL.md", include_str!("skills/house-style/SKILL.md"))
            .file("logo.png", include_bytes!("skills/house-style/logo.png").as_slice()),
    )
    .folder("/opt/eyespy/skills")
    .personal()
    .project();
```

| Source | What it is |
| --- | --- |
| `embedded` | A skill built into your program: its `SKILL.md` and any files beside it, by their paths in its folder. CAF writes them, read-only, to a folder of its own in its tools folder (`ToolsConfig::folder`) each time it starts, replacing what was there, so the agent can read the files its `SKILL.md` points to. At most 16 MiB a skill. |
| `folder` | A folder of skills on disk: each folder in it holding a `SKILL.md` is one. Read again for each chat, so a skill added there is seen by the next chat to open. A folder that isn't there has no skills. |
| `personal` | The user's own, in `~/.agents/skills`, where other agents read them. |
| `project` | The chat's project's, in `.agents/skills`, for a chat that [trusts its project](#trusting-a-project) only. |

There are none by default: a chat has no skills until you give CAF some.

**The order is yours, and the first holder of a name wins.** Sources are
read in the order you give them, and a skill named as one already found is
left out. A copy that's broken still holds its name, so a skill that can't
be used is never silently swapped for another of the same name, which
might do something else: the user sees why it can't be used, and fixes it.
Embedding your app's own skills first keeps a user's from taking their
names.

## Choosing a chat's

A chat has every skill there is by default. Choose otherwise in its
`Tools`:

```rust
let open = OpenChat::new("claude", folder)
    .with_tools(Tools::caf(CafTool::ALL).with_skills(SkillChoice::only(["house-style", "release"])));
```

| `SkillChoice` | The chat has |
| --- | --- |
| `All` | Every skill its sources hold. The default. |
| `Only(names)` | Only these. A name found in no source is listed as missing (`SkillProblem::Missing`), and the chat opens all the same. |
| `None` | None. |

**A chat with a skill the model may use is served Skill**, last of CAF's
own tools, whether it was given any of the others or not. One whose skills
are all only the user's, or can't be used, isn't, though the user's
`/name` still works. `CafTool` has `Skill`, but it isn't in
`CafTool::ALL`: you never give it, CAF does.

**Nothing about skills is saved** but which skill a message ran (below).
Give a restored chat its choice again in `RestoreChat::tools`, and its
trust with `RestoreChat::trusting_project`, as you give it its tools: one
restored without them has every skill, from every source but its
project's.

## Trusting a project

A project's `.agents/skills` holds whatever anyone who could write to the
project left there: a repository cloned from the internet, a pull request
being reviewed. A skill is instructions the agent follows, so CAF reads a
project's only for a chat your program says trusts it:

```rust
let open = OpenChat::new("claude", folder).with_tools(tools).trusting_project();
```

**Only your program can say so.** A viewer's request to open a chat
(`OpenRequest`) has no way to ask: your `ViewerRules::open` decides, as it
decides everything else about a chat a viewer opens. Ask the user, once
for each project, as an editor asks before running a folder's tasks, and
remember what they said.

For a chat that trusts its project, CAF looks in `.agents/skills` in the
chat's folder, then in each folder above it, nearest first, up to the root
of the git repository it's in, or in the chat's folder alone if it's in
none. So a skill in a package's folder comes before one of the same name
at the repository's root. It reads a project's skills warily: it follows
no symbolic links, reads only folders and files that are the user's own,
and reads at most 128 skills from a project.

## Writing a skill

A skill is a folder, named as the skill, holding a `SKILL.md`: YAML
frontmatter between `---` lines, then the instructions, in Markdown.

```markdown
---
name: release
description: Cut a release of this app. Use it when asked to release, ship or tag a version.
argument-hint: "[version]"
---

Cut release $ARGUMENTS.

1. Check the changelog has an entry for it, as `${SKILL_DIR}/changelog.md` shows.
2. ...
```

| Field | What it is |
| --- | --- |
| `name` | Required: 1 to 64 lowercase letters, digits and hyphens, with no hyphen first, last or twice in a row, and the same as its folder's name. |
| `description` | Required: what it's for and when to use it, in at most 1,024 characters. It's all the model chooses by, so say when. |
| `argument-hint` | What to give it, such as `[version]`: shown to the user beside `/name`. |
| `user-invocable` | Whether the user may run it with `/name`. True unless it says `false`. |
| `disable-model-invocation` | Whether only the user may use it: the model isn't told of it, and can't use it. False unless it says `true`. |
| `license`, `compatibility`, `metadata` | Allowed; CAF doesn't use them. |

Any other field is ignored.

**As it's loaded,** CAF puts in what it was given:

- `$ARGUMENTS` becomes what the user typed after `/name`, or the model's
  `args`. A skill that doesn't use `$ARGUMENTS`, given something, has
  `Arguments:` and it added at its end.
- `${SKILL_DIR}`, and `${CLAUDE_SKILL_DIR}` as Claude Code spells it,
  become the skill's folder: where its other files are.

A skill is read afresh each time it's used, so a change to it is seen at
once, without opening the chat again.

### What makes a skill unusable

Some skills are written for things CAF doesn't do. Rather than half-run
one, CAF lists it as one that **can't be used**, saying why
(`SkillInfo::problem`, a `SkillProblem`), so the user can see it and fix
it. The model is never told of it, and using it is refused.

| `SkillProblem` | It can't be used because |
| --- | --- |
| `BadName` | It has no name, or its name isn't one, as above. |
| `NameMismatch { folder }` | Its name isn't its folder's. |
| `NoDescription` | It has no description. |
| `DescriptionTooLong` | Its description is longer than 1,024 characters. |
| `TooBig` | Its `SKILL.md` is bigger than 64 KiB, or, embedded, its files come to more than 16 MiB. |
| `Unsupported(field)` | It asks for something CAF doesn't do, by one of these fields: `allowed-tools`, `disallowed-tools`, `model`, `effort`, `context`, `agent`, `hooks`, `background`, `shell` or `paths`. |
| `ShellLines` | It runs shell commands as it's loaded: a line `` !`command` ``, or a block fenced with ```` ```! ````. |
| `NumberedArguments` | It takes its arguments by number, `$ARGUMENTS[1]`: CAF gives them whole. A bare `$1` isn't one: CAF never puts anything in its place, so it's left as text, such as a price. |
| `BadFrontmatter(why)` | Its frontmatter isn't YAML CAF can read. |
| `Unreadable(why)` | Its `SKILL.md` couldn't be read. |
| `Missing` | It's named by `SkillChoice::Only`, and is in no source: its source is `SkillSource::Nowhere`. |
| `TooSlow { ms }` | Loading it for the user's `/name` took longer than CAF waits (`Timers::skills_read`, 3 seconds). Only a failed turn says this: it may load next time. |

**Examples aren't instructions.** A shell line or an argument taken by
number inside a block of code, fenced with ```` ``` ```` or `~~~`, or
indented four spaces, is only an example the skill shows, and doesn't
make it unusable. A block fenced with ```` ```! ```` is the exception: it
runs its lines, so it does. Blocks are found as CommonMark finds them at
the top of the file; in a block quote, nothing is code.

**Limits.** A chat has at most 256 skills, 128 of them from its project,
and CAF looks in at most 2,048 folders finding them, in order of their
names: past either, the rest are left out. Below 8,192 entries in a
folder, what's left out doesn't depend on the order the disk lists them
in; past that, only the first 8,192 it lists are read. Folders whose names
start with a dot are passed over.

## When they're read

A chat's skills are read as its agent session is about to open: as it
first opens, and each time it opens again, such as once it's restored. So
a skill added to a folder is seen by the next session, and the listing the
model is given matches the skills it can use.

The tools driver reads them, off CAF's loop, and the session waits for
them, at most 3 seconds (`Timers::skills_read`). Past that, or if reading
them fails, the session opens without skills, and the chat says so in a
note (`Note::SkillsUnread`): *This chat's skills couldn't be read, so
the agent started without them. They'll be read again when it's opened
again.*, with why, in brackets, after *couldn't be read*.

What CAF knows of each skill is a `SkillInfo`: its name, description,
hint, who may use it, where it came from and why it can't be used, if it
can't. Never its instructions, nor its files.

| To know a chat's skills | Use |
| --- | --- |
| In your program | `ChatHandle::skills`, as they were last read, or `Core::skills` on another runtime |
| In a viewer | `ToViewer::Skills`, sent to every viewer as it connects, for each chat whose skills have been read, and each time a chat's are read; the TypeScript SDK keeps them, as `Connection.skills(chat)` and `onSkills` |
| Before any chat, for a settings screen | `Caf::read_skills(folder, trust_project)`: what a chat in that folder would have |

## What the model sees

**A listing in its system prompt**, after CAF's own instructions and
before yours, of the skills the model may use and can be used:

```text
The following skills are available for use with the Skill tool:

- house-style: How this app's reports are laid out. Use it when writing a report.
- release: Cut a release of this app. Use it when asked to release, ship or tag a version.
```

It's at most 8 KiB. Past that, descriptions are left off from the end of
the list first, and then skills, with *…and 3 more skills* in their place.
Skills only the user may run, and those that can't be used, aren't listed.

**The Skill tool**, `mcp__caf__Skill` to Claude, takes the skill's name
and, if it likes, what to give it: `{skill, args?}`. Its description is
Claude Code's, so the model uses it as it was trained to. It runs without
asking anyone, as it only reads, and its hints say so: read-only, of kind
`Read`. The model is given:

```text
Base directory for this skill: /opt/eyespy/skills/release

<the skill's instructions, with $ARGUMENTS and its folder put in>
```

The model reads any other file of the skill's with Read, from that folder.
A call that can't be done is answered, as Claude Code answers:

| What happened (`SkillLoad`) | The model is told |
| --- | --- |
| `Unknown` | *Unknown skill: x. Did you mean y?*, naming the chat's skill most like it, or *Unknown skill: x* if none is. |
| `Unusable` | *The x skill can't be used:* and why. |
| `UserOnly` | *Only the user can use x, by typing /x.* |
| `Gone` | *The x skill is no longer available.*: it was deleted since it was listed. |
| `Failed` | *The x skill couldn't be read:* and why. |

In the transcript, the call is titled *Use skill x*, and its action is
`Action::UseSkill`, with the name the model gave.

## What the user does: `/name`

A message that starts with `/` and the name of one of the chat's skills
the user may run, after any white space, runs it: `/release 2.4.0`. CAF
loads the skill, with what follows the name as its `$ARGUMENTS`, and sends
the agent:

```text
The user ran the release skill: /release 2.4.0

Base directory for this skill: /opt/eyespy/skills/release

Cut release 2.4.0.
...
```

CAF decides whether a message runs a skill just before it goes to the
agent, once the session's skills have been read, so a restored chat's
first message can run one too. The message is kept as the user typed it,
and marked with the skill it ran once the skill has loaded
(`Change::TurnSkill`, setting `UserMessage::skill`). Only CAF sets it: one
your program or a viewer sets is cleared. It's saved with the chat, so a
transcript marks the message the same after a restore.

A `/word` that isn't one of the chat's skills, or is one only the model
may use, is sent as it is, as plain text: the user may mean a path.

If the skill can't be loaded, as it was deleted, became one that can't be
used, or took longer than 3 seconds to load, nothing is sent: the turn fails with
`FailureReason::SkillUnavailable`, naming the skill and why, and the user
can send the message again once it's fixed.

How a composer offers the user's skills as they type `/`, and how the
transcript marks a message that ran one, are in
[The composer](~caf/standard-interface/composer#skills) and
[The transcript](~caf/standard-interface/transcript#a-message-that-ran-a-skill).

## Checking your skills in a test

Two functions read skills as the tools driver does, for your tests:

```rust
#[tokio::test]
async fn our_skills_can_all_be_used() {
    let skills = eyespy::skills();
    for skill in caf_driver_tokio::try_skills(&skills, Path::new("/tmp"), false).await {
        assert_eq!(skill.problem, None, "{} can't be used", skill.name);
    }
}

#[tokio::test]
async fn release_is_given_its_version() {
    let loaded = caf_driver_tokio::load_skill(&eyespy::skills(), Path::new("/tmp"), false, "release", "2.4.0").await;
    let SkillLoad::Loaded { text } = loaded else { panic!("{loaded:?}") };
    assert!(text.contains("Cut release 2.4.0."));
}
```

`try_skills` lists the skills a chat in a folder would have, its
project's only if you say it trusts it; `load_skill` loads one as the
user's `/name` would. Neither touches CAF's own folders: an embedded
skill's files go to a temporary folder of their own, which is removed
before they return.

## Recordings and saves

Reading and loading skills are events the core is given, so a recording
replays them, and the debugger shows them step by step. Saves are version
10 of the format: version 10 added the skill a message ran
(see [A save stays readable](~caf/getting-started/saving-and-restoring-chats#a-save-stays-readable)).
