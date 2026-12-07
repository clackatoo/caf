//! A chat's skills ([`skill`](crate::skill)): reading them as its session
//! is about to open, serving Skill to a chat with any, and running one
//! for the user's `/name`.
//!
//! As a chat's session is about to open, if the app gave places to find
//! skills ([`Serving::skills`](crate::event::Serving::skills)) and the
//! chat may use any, the tools driver is asked for them
//! ([`ToolDirective::ReadSkills`]), and the session waits for the answer,
//! for at most [`Timers::skills_read`](crate::host::Timers::skills_read).
//! Read, they're the chat's until its session next opens: the model is
//! told of them in its system prompt ([`listing`]), and the chat is served
//! Skill ([`CafTool::Skill`]) if any is the model's to use. If reading
//! them fails or takes too long, the session opens without them, and the
//! chat says so ([`Note::SkillsUnread`]). An answer that isn't the read
//! the chat waits for now is late, and ignored.
//!
//! A message that begins with `/name`, for a skill of the chat's the user
//! may use, runs it. That's decided as it's about to go to the agent, with
//! the skills read for the session it goes to, so one sent while they're
//! read, as a restored chat's first message is, runs its skill too. The
//! tools driver loads the skill ([`ToolDirective::LoadSkill`]); the
//! message, recorded as typed, is marked with it
//! ([`Change::TurnSkill`], [`UserMessage::skill`]); and the agent is sent
//! what the user typed with the skill's text. If the load fails, or takes
//! longer than `skills_read`, the turn fails
//! ([`FailureReason::SkillUnavailable`]), and nothing is sent.

use super::clean::agent_text;
use super::state::{Loading, Open, SkillLoading, SkillsRead};
use super::{Core, report};
use crate::change::Change;
use crate::chat::{
    AppData, AppItem, Failure, FailureReason, Note, Part, Remedy, Starter, TurnLife, UserMessage,
};
use crate::directive::{Directive, Level, ToolDirective};
use crate::event::SkillEvent;
use crate::ids::{ChatId, SkillRequest, TurnId};
use crate::profiles::CAF_SERVER;
use crate::skill::{MOST_SKILLS, SkillChoice, SkillInfo, SkillLoad, SkillProblem, listing};
use crate::time::Now;
use crate::tool::CafTool;

impl<A: AppItem, D: AppData> Core<A, D> {
    /// Whether `chat`'s session may open now, as far as its skills go:
    /// they're read, or given up on, or not to be read. If they're due to
    /// be read, the tools driver is asked for them, and the session waits.
    pub(super) fn skills_ready(
        &mut self,
        now: Now,
        chat: ChatId,
        out: &mut Vec<Directive<A, D>>,
    ) -> bool {
        let reads = self.serving.as_ref().is_some_and(|serving| serving.skills);
        let Some(run) = self.runs.get(&chat) else {
            return false;
        };
        if !reads || run.skills.choice == SkillChoice::None {
            return true;
        }
        match run.skills.read {
            SkillsRead::Done => return true,
            SkillsRead::Asked { .. } => return false,
            SkillsRead::Due => {}
        }
        let Some(whole) = self.chats.get(&chat) else {
            return false;
        };
        let cwd = whole.cwd.clone();
        let request = SkillRequest(self.ids.take());
        let by = now.mono.after(self.host.timers.skills_read);
        let Some(run) = self.runs.get_mut(&chat) else {
            return false;
        };
        run.skills.read = SkillsRead::Asked { request, by };
        out.push(Directive::Tool(ToolDirective::ReadSkills {
            chat,
            request,
            cwd,
            choice: run.skills.choice.clone(),
            trust_project: run.skills.trust_project,
        }));
        false
    }

    /// `chat`'s skills are to be read again before its session next opens:
    /// it opened, with those read for it, or it stopped opening, and any
    /// read under way is for nothing. Whatever was read is kept till then.
    pub(super) fn skills_due(&mut self, chat: ChatId) {
        if let Some(run) = self.runs.get_mut(&chat) {
            run.skills.read = SkillsRead::Due;
        }
    }

    /// Says what's wrong with the skills `chat` was given as it opened:
    /// a Warn if `choice` names skills, but the app gave no places to find
    /// any, so it has none; and a Debug note if the app gave it Skill
    /// itself (`gave_skill`), which is dropped, as only CAF serves it.
    pub(super) fn tell_of_skills(
        &self,
        chat: ChatId,
        (choice, gave_skill): (&SkillChoice, bool),
        out: &mut Vec<Directive<A, D>>,
    ) {
        let reads = self.serving.as_ref().is_some_and(|serving| serving.skills);
        if !reads && matches!(choice, SkillChoice::Only(_)) {
            report(
                out,
                Level::Warn,
                format!(
                    "chat {} chose skills by name, but the app gave no places to find skills: it has none",
                    chat.0
                ),
            );
        }
        if gave_skill {
            report(
                out,
                Level::Debug,
                format!(
                    "chat {} was given Skill, which CAF alone serves, to a chat with skills: dropped",
                    chat.0
                ),
            );
        }
    }

    /// The listing of `chat`'s skills for its system prompt, if any is
    /// listed: only if it's served Skill, to use them with.
    pub(super) fn skills_listing(&self, chat: ChatId) -> Option<String> {
        let run = self.runs.get(&chat)?;
        if !run.caf_tools.contains(&CafTool::Skill) {
            return None;
        }
        listing(&run.skills.known)
    }

    /// The tools driver reported what came of reading `chat`'s skills, or
    /// loading one.
    pub(super) fn skill_event(
        &mut self,
        now: Now,
        chat: ChatId,
        event: SkillEvent,
        out: &mut Vec<Directive<A, D>>,
    ) {
        match event {
            SkillEvent::Read { request, skills } => {
                self.skills_read(now, chat, request, skills, out)
            }
            SkillEvent::Loaded { request, load } => {
                self.skill_loaded(now, chat, request, load, out)
            }
        }
    }

    /// The tools driver read `chat`'s skills, as `request` asked, or
    /// couldn't. Unless the chat waits for that read now, it's late, and
    /// ignored.
    fn skills_read(
        &mut self,
        now: Now,
        chat: ChatId,
        request: SkillRequest,
        skills: Result<Vec<SkillInfo>, String>,
        out: &mut Vec<Directive<A, D>>,
    ) {
        let Some(run) = self.runs.get_mut(&chat) else {
            return;
        };
        let asked =
            matches!(run.skills.read, SkillsRead::Asked { request: asked, .. } if asked == request);
        // The read the chat asked for, but it stopped opening since: it's
        // read again as it next opens. A guard: every way a chat stops
        // opening already makes its skills due, so no path reaches this
        // today.
        if asked && run.open != Open::Wanted {
            run.skills.read = SkillsRead::Due;
        }
        if !asked || run.open != Open::Wanted {
            return report(
                out,
                Level::Debug,
                format!(
                    "chat {}'s skills, read as request {}, came after it stopped waiting: ignored",
                    chat.0, request.0
                ),
            );
        }
        match skills {
            Ok(mut skills) => {
                skills.truncate(MOST_SKILLS);
                self.skills_known(chat, skills, out);
            }
            Err(why) => {
                let why = agent_text(&why, self.host.limits.failure_text);
                self.skills_known(chat, Vec::new(), out);
                self.say(now, chat, Note::SkillsUnread { why });
            }
        }
        self.skills_settled(now, chat, out);
    }

    /// `chat`'s skills weren't read by the time its session stopped
    /// waiting for them: it opens without them, and says so. A chat no
    /// longer opening just reads them again next time.
    pub(super) fn skills_overdue(
        &mut self,
        now: Now,
        chat: ChatId,
        out: &mut Vec<Directive<A, D>>,
    ) {
        let Some(run) = self.runs.get_mut(&chat) else {
            return;
        };
        if run.open != Open::Wanted {
            run.skills.read = SkillsRead::Due;
            return;
        }
        let wait = self.host.timers.skills_read;
        self.skills_known(chat, Vec::new(), out);
        let why = format!("reading them took longer than {}", seconds(wait));
        self.say(now, chat, Note::SkillsUnread { why });
        self.skills_settled(now, chat, out);
    }

    /// `chat`'s skills are read, or given up on: its session opens.
    fn skills_settled(&mut self, now: Now, chat: ChatId, out: &mut Vec<Directive<A, D>>) {
        let Some(run) = self.runs.get_mut(&chat) else {
            return;
        };
        run.skills.read = SkillsRead::Done;
        let conn = run.conn;
        self.advance(now, conn, out);
    }

    /// `chat`'s skills are `skills` from now on: it's served Skill if the
    /// model may use any of them, and not otherwise, with CAF's MCP server
    /// sent and served to it if it now has any tools CAF serves, and not
    /// if it has none.
    fn skills_known(
        &mut self,
        chat: ChatId,
        skills: Vec<SkillInfo>,
        out: &mut Vec<Directive<A, D>>,
    ) {
        let wants = listing(&skills).is_some();
        let Some(run) = self.runs.get_mut(&chat) else {
            return;
        };
        run.skills.known = skills;
        let has = run.caf_tools.contains(&CafTool::Skill);
        if wants == has {
            return;
        }
        let had_tools = run.has_tools();
        if wants {
            run.caf_tools.push(CafTool::Skill);
        } else {
            run.caf_tools.retain(|tool| *tool != CafTool::Skill);
        }
        let (has_tools, caf_tools, app_tools) = (
            run.has_tools(),
            run.caf_tools.clone(),
            run.app_tools.clone(),
        );
        match (had_tools, has_tools) {
            (false, true) => match self.caf_server(chat, &caf_tools, &app_tools) {
                Ok(Some(server)) => {
                    if let Some(run) = self.runs.get_mut(&chat) {
                        run.mcp_sent.0.push(server);
                    }
                }
                // The relay's command can't be sent as it is: as a chat with
                // no tools never sends it, nothing checked it before.
                _ => {
                    if let Some(run) = self.runs.get_mut(&chat) {
                        run.caf_tools.retain(|tool| *tool != CafTool::Skill);
                    }
                    return report(
                        out,
                        Level::Warn,
                        format!(
                            "chat {} can't be served Skill: CAF's server can't be sent",
                            chat.0
                        ),
                    );
                }
            },
            (true, false) => {
                if let Some(run) = self.runs.get_mut(&chat) {
                    run.mcp_sent.0.retain(|server| server["name"] != CAF_SERVER);
                }
                out.push(Directive::Tool(ToolDirective::Unserve { chat }));
                return;
            }
            _ => {}
        }
        self.serve(chat, out);
    }

    /// The skill `message` runs, by name, if it begins with `/name` for
    /// one of `chat`'s skills, as read for its session, that the user may
    /// use. One that can't be used is still run, and the tools driver says
    /// why it can't.
    pub(super) fn skill_run_by(&self, chat: ChatId, message: &UserMessage) -> Option<String> {
        let (name, _) = invoked(message)?;
        let run = self.runs.get(&chat)?;
        // By name exactly, on purpose: a skill's is lowercase, so `/Review`
        // is no skill's, and goes as typed.
        (run.skills.known.iter())
            .find(|skill| skill.name == name && skill.user_invocable)
            .map(|skill| skill.name.clone())
    }

    /// What to send the agent for `chat`'s turn `turn`, whose `message`
    /// runs the skill `skill`, once it's loaded: "The user ran the x
    /// skill: ", what they typed, a blank line, and the skill's text.
    /// `None` while it's being loaded: if it isn't asked for yet, it's
    /// asked for now.
    pub(super) fn skill_prompt(
        &mut self,
        now: Now,
        chat: ChatId,
        turn: TurnId,
        (message, skill): (&UserMessage, &str),
        out: &mut Vec<Directive<A, D>>,
    ) -> Option<String> {
        let run = self.runs.get(&chat)?;
        let typed = match message.parts.as_slice() {
            [Part::Text(text)] => text.trim(),
            _ => "",
        };
        match &run.skills.load {
            Some(load) if load.turn == turn => match &load.state {
                Loading::Loaded(text) => {
                    return Some(format!("The user ran the {skill} skill: {typed}\n\n{text}"));
                }
                Loading::Asked { .. } => return None,
            },
            _ => {}
        }
        let args = invoked(message).map_or("", |(_, args)| args).to_owned();
        let request = SkillRequest(self.ids.take());
        let by = now.mono.after(self.host.timers.skills_read);
        let run = self.runs.get_mut(&chat)?;
        run.skills.load = Some(SkillLoading {
            turn,
            skill: skill.to_owned(),
            state: Loading::Asked { request, by },
        });
        out.push(Directive::Tool(ToolDirective::LoadSkill {
            chat,
            request,
            name: skill.to_owned(),
            args,
        }));
        None
    }

    /// The tools driver loaded one of `chat`'s skills, as `request` asked:
    /// its turn is sent with it, or, if it couldn't be, fails. Unless the
    /// turn waits for that load now, it's late, and ignored.
    fn skill_loaded(
        &mut self,
        now: Now,
        chat: ChatId,
        request: SkillRequest,
        load: SkillLoad,
        out: &mut Vec<Directive<A, D>>,
    ) {
        let asked = self.runs.get(&chat).and_then(|run| match &run.skills.load {
            Some(SkillLoading {
                turn,
                skill,
                state: Loading::Asked { request: asked, .. },
            }) if *asked == request => Some((*turn, skill.clone())),
            _ => None,
        });
        let Some((turn, skill)) = asked.filter(|&(turn, _)| self.is_waiting(chat, turn)) else {
            return report(
                out,
                Level::Debug,
                format!(
                    "chat {}'s skill, loaded as request {}, came after it stopped waiting: ignored",
                    chat.0, request.0
                ),
            );
        };
        let (why, remedy) = match load {
            SkillLoad::Loaded { text } => {
                // The message is marked with it, once, before it goes.
                let marked = match self.turn(chat, turn).map(|each| &each.starter) {
                    Some(Starter::User(message)) => message.skill.is_some(),
                    _ => true,
                };
                if !marked {
                    let skill = skill.clone();
                    self.record(chat, Change::TurnSkill { turn, skill });
                }
                if let Some(run) = self.runs.get_mut(&chat) {
                    run.skills.load = Some(SkillLoading {
                        turn,
                        skill,
                        state: Loading::Loaded(text),
                    });
                }
                return self.pump(now, chat, out);
            }
            SkillLoad::Unusable(problem) => (problem, None),
            // Reading it may work next time.
            SkillLoad::Failed(why) => (
                SkillProblem::Unreadable(agent_text(&why, self.host.limits.failure_text)),
                Some(Remedy::SendAgain),
            ),
            // Gone since it was read, or never the chat's after all; and
            // the user may use it, as it was run.
            _ => (SkillProblem::Missing, None),
        };
        self.skill_failed(now, chat, (turn, skill), (why, remedy), out);
    }

    /// The skill for `chat`'s next turn wasn't loaded in time: the turn
    /// fails.
    pub(super) fn skill_load_overdue(
        &mut self,
        now: Now,
        chat: ChatId,
        out: &mut Vec<Directive<A, D>>,
    ) {
        let Some((turn, skill)) = (self.runs.get(&chat))
            .and_then(|run| run.skills.load.as_ref())
            .map(|load| (load.turn, load.skill.clone()))
        else {
            return;
        };
        if !self.is_waiting(chat, turn) {
            if let Some(run) = self.runs.get_mut(&chat) {
                run.skills.load = None;
            }
            return;
        }
        let ms = u64::try_from(self.host.timers.skills_read.as_millis()).unwrap_or(u64::MAX);
        let why = SkillProblem::TooSlow { ms };
        // It may load in time next time.
        let remedy = Some(Remedy::SendAgain);
        self.skill_failed(now, chat, (turn, skill), (why, remedy), out);
    }

    /// `chat`'s turn `turn`, which runs the skill `skill`, fails, as the
    /// skill couldn't be loaded, for `why`, with `remedy` if sending it
    /// again may work: nothing is sent, and the next turn waiting goes.
    fn skill_failed(
        &mut self,
        now: Now,
        chat: ChatId,
        (turn, skill): (TurnId, String),
        (why, remedy): (SkillProblem, Option<Remedy>),
        out: &mut Vec<Directive<A, D>>,
    ) {
        if let Some(run) = self.runs.get_mut(&chat) {
            run.skills.load = None;
        }
        let failure = Failure {
            reason: FailureReason::SkillUnavailable { skill, why },
            agent_said: None,
            remedy,
        };
        self.set_life(now, chat, turn, TurnLife::Failed(failure));
        self.pump(now, chat, out);
    }

    /// Whether `chat`'s turn `turn` waits to be sent.
    fn is_waiting(&self, chat: ChatId, turn: TurnId) -> bool {
        self.turn(chat, turn)
            .is_some_and(|each| each.life == TurnLife::Waiting)
    }
}

/// The skill `message` names, and what it gives it, if it begins with
/// `/name`, after any white space: its one part, as a command is always
/// alone.
fn invoked(message: &UserMessage) -> Option<(&str, &str)> {
    let [Part::Text(text)] = message.parts.as_slice() else {
        return None;
    };
    let rest = text.trim_start().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (!name.is_empty()).then_some((name, args.trim()))
}

/// `wait` in words, as seconds: "3 s".
fn seconds(wait: std::time::Duration) -> String {
    format!("{} s", wait.as_secs_f64())
}
