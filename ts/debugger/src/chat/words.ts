// What the chat view says about CAF's states and reasons, in CAF's words.
//
// A later CAF may send a reason this view doesn't know, so every `switch`
// on one has a `default` that names it by its tag: the types list only
// the ones this version knows, but a new one still comes through.

import type {
  BadQuery,
  CannotInstall,
  CannotRestore,
  ChatId,
  ChatState,
  DeepReadonly,
  FailureReason,
  Incompatible,
  InstallFailure,
  InstallState,
  LearnFailure,
  Lost,
  Note,
  OptionKind,
  Refused,
  Remedy,
  SavedState,
  SettingChoice,
  SignedInAs,
  SignInState,
  SkillProblem,
  ToolKind,
  ToolStatus,
  ToolNamed,
  TurnLife,
} from '@clackatoo/caf'
import { CafError } from '@clackatoo/caf'

/** The tag of a value this view doesn't know, from a later CAF. */
export function tagOf(value: unknown): string {
  if (typeof value === 'object' && value !== null && 'type' in value) {
    const type = (value as { type: unknown }).type
    if (typeof type === 'string') return type
  }
  return '?'
}

/** A chat's state, in a word or two. */
export function stateLabel(state: DeepReadonly<ChatState>): string {
  switch (state.type) {
    case 'Opening':
      return 'Opening'
    case 'Open':
      return 'Open'
    case 'Lost':
      return 'Lost'
    case 'Closed':
      return 'Closed'
    case 'Idle':
      return 'Not running'
    case 'WaitingForAgent':
      return 'Waiting for its agent'
    default:
      return `Unknown state (${tagOf(state)})`
  }
}

/** Why a chat lost its session, in one sentence. Detail (what the system or agent said) is drawn apart. */
export function lostText(reason: DeepReadonly<Lost>): string {
  switch (reason.type) {
    case 'CouldNotStart':
      return "The agent couldn't be started."
    case 'AgentStopped':
      return 'The agent stopped.'
    case 'Restarted':
      return 'The agent was restarted, for this chat or another sharing it.'
    case 'SignInNeeded':
      return 'The agent wants you to sign in first.'
    case 'Refused':
      return 'The agent refused to open the session.'
    case 'Stopped':
      return 'You stopped it opening.'
    case 'Incompatible':
      return `The agent can't do what this chat needs: ${incompatibleText(reason.value)}`
    case 'InUse':
      return 'Another chat already has this session open, and one session is never open twice.'
    case 'ShutDown':
      return 'CAF was shut down.'
    default:
      return `The session was lost, for a reason this viewer doesn't know (${tagOf(reason)}).`
  }
}

/**
 * What the user's next message does about a lost session, or null if it
 * can't help: after a shutdown, or an adapter that can't do what the chat
 * needs.
 */
export function lostNext(reason: DeepReadonly<Lost>): string | null {
  switch (reason.type) {
    case 'CouldNotStart':
      return 'Your next message tries to start it again.'
    case 'SignInNeeded':
      return 'Sign in, then send a message to open it again.'
    case 'Incompatible':
      return reason.value.type === 'BadAnswer' ? 'Your next message tries again.' : null
    case 'ShutDown':
      return null
    case 'AgentStopped':
    case 'Restarted':
    case 'Refused':
    case 'Stopped':
    case 'InUse':
      return 'Your next message opens it again.'
    default:
      return null
  }
}

/** What an adapter can't do, finishing `lostText`'s sentence. */
export function incompatibleText(what: DeepReadonly<Incompatible>): string {
  switch (what.type) {
    case 'Protocol':
      return what.value.version === null
        ? "it speaks a version of ACP that CAF doesn't."
        : `it speaks version ${what.value.version} of ACP, which CAF doesn't.`
    case 'HttpMcp':
      return "it can't reach MCP servers over HTTP, and this chat has one."
    case 'BadAnswer':
      return 'its answer made no sense.'
    case 'OwnTools':
      return "it isn't the adapter its profile is for, so CAF can't turn off its own tools, and won't run it."
    default:
      return `a reason this viewer doesn't know (${tagOf(what)}).`
  }
}

/** Why a turn failed, in CAF's own words. */
export function failureText(reason: DeepReadonly<FailureReason>): string {
  switch (reason.type) {
    case 'TooLong':
      return "The answer hit the model's length limit."
    case 'TooManySteps':
      return 'The agent hit its limit of steps for one turn.'
    case 'Refused':
      return "The model refused. The message and everything after it are gone from the agent's memory."
    case 'SignInNeeded':
      return 'The agent wants you to sign in.'
    case 'AccessDenied':
      return "The account or its credentials can't be used: signing in again doesn't fix it."
    case 'BadRequest':
      return "The agent's provider refused the request as it stood. Sending it again won't help."
    case 'UsageLimit':
      return 'The agent hit a usage limit.'
    case 'ProviderError':
      return "The agent's provider was overloaded or failed."
    case 'AgentStopped':
      return 'The agent stopped while working on it.'
    case 'DidNotStop':
      return "The agent didn't stop when asked, so CAF ended the turn and restarted the session."
    case 'BadAnswer':
      return "The agent's answer made no sense."
    case 'SettingNotApplied':
      return "A setting chosen for this chat, such as a model, couldn't be applied, so CAF didn't send the message. The app's default, or else the agent's own, applies now: sending it again uses that."
    case 'SkillUnavailable':
      return `The ${reason.value.skill} skill couldn't be loaded, so CAF didn't send the message: ${skillProblemText(reason.value.why)}`
    case 'Other':
      return 'The agent reported an error.'
    default:
      return `It failed, for a reason this viewer doesn't know (${tagOf(reason)}).`
  }
}

/**
 * Why a skill can't be used, as words to follow "can't be used: ", as a
 * sentence: caf-core's `SkillProblem::words`, which the model is told,
 * without the backticks that would be Markdown's, as nothing here draws
 * Markdown.
 */
export function skillProblemText(problem: DeepReadonly<SkillProblem>): string {
  return coreWords(problem).replaceAll('`', '')
}

/** caf-core's `SkillProblem::words`, as a sentence. */
function coreWords(problem: DeepReadonly<SkillProblem>): string {
  switch (problem.type) {
    case 'BadName':
      return "its name isn't one: 1 to 64 lowercase letters, digits and hyphens, with no hyphen first, last or twice in a row."
    case 'NameMismatch':
      return `its name isn't its folder's, \`${problem.value.folder}\`.`
    case 'NoDescription':
      return 'it has no description.'
    case 'DescriptionTooLong':
      return 'its description is longer than 1024 characters.'
    case 'TooBig':
      return "it's too big: a SKILL.md may be at most 64 KiB, and a skill built into the app 16 MiB."
    case 'Unsupported':
      return `it uses \`${problem.value}\`, which CAF doesn't support.`
    case 'ShellLines':
      return "it runs shell commands as it's loaded, which CAF doesn't support."
    case 'NumberedArguments':
      return "it takes its arguments by number ($ARGUMENTS[N]), which CAF doesn't support."
    case 'BadFrontmatter':
      return `its frontmatter can't be read: ${problem.value}.`
    case 'Unreadable':
      return `its SKILL.md can't be read: ${problem.value}.`
    case 'Missing':
      return "it can't be found."
    case 'TooSlow':
      return `it took longer than ${problem.value.ms / 1000} s to load.`
    default:
      return `a reason this viewer doesn't know (${tagOf(problem)}).`
  }
}

/**
 * What the user can do about a failure, for the remedies the view can't
 * carry out itself (Send again is a button). Null for Send again.
 */
export function remedyText(remedy: DeepReadonly<Remedy>): string | null {
  switch (remedy.type) {
    case 'SendAgain':
      return null
    case 'SignIn':
      return 'Sign in to the agent, then send again.'
    case 'NewChat':
      return 'Start a new chat with the same agent and folder.'
    default:
      return `CAF suggests a remedy this viewer doesn't know (${tagOf(remedy)}).`
  }
}

/** Something CAF says in a turn. */
export function noteText(note: DeepReadonly<Note>): string {
  switch (note.type) {
    case 'SessionGone':
      return "The agent no longer had this chat's session, so a new one was opened: it remembers nothing from before."
    case 'CannotContinue':
      return "The agent can't continue sessions, so a new one was opened: it remembers nothing from before."
    case 'SessionStuck':
      return "The agent's session was stuck and couldn't be closed, so a new one was opened: it remembers nothing from before."
    case 'NotInstalled':
      return "The agent isn't installed, so the message that waited for it was stopped."
    case 'InstallFailed':
      return "The agent's install failed, so the message that waited for it was stopped."
    case 'SignedIn':
      return 'You signed in to the agent: send the message again to try it now.'
    case 'ToolsLost':
      return "CAF's tools stopped working for this conversation; they'll be back when it's opened again."
    case 'ToolsChanged':
      return toolsChangedText(note.value.changed, note.value.removed)
    case 'SkillsUnread':
      return `This chat's skills couldn't be read (${note.value.why}), so the agent started without them. They'll be read again when it's opened again.`
    case 'AgentChanged':
    case 'NotOffered':
    case 'NotApplied':
      return notePieces(note)
        .map((piece) => piece.text)
        .join('')
    default:
      return `A note this viewer doesn't know (${tagOf(note)}).`
  }
}

/** "This chat's tools changed since it was last open: *A* changed, and *B* was removed. The agent has been told." */
function toolsChangedText(
  changed: DeepReadonly<ToolNamed[]>,
  removed: DeepReadonly<ToolNamed[]>,
): string {
  const list = (titles: string[]) =>
    titles.length < 2 ? titles.join('') : `${titles.slice(0, -1).join(', ')} and ${titles[titles.length - 1]}`
  const parts: string[] = []
  if (changed.length > 0) parts.push(`${list(changed.map((tool) => tool.title))} changed`)
  if (removed.length > 0) {
    parts.push(`${list(removed.map((tool) => tool.title))} ${removed.length > 1 ? 'were' : 'was'} removed`)
  }
  return `This chat's tools changed since it was last open: ${parts.join(', and ')}. The agent has been told.`
}

/** A run of a note's text: the agent's own id for a choice is shown in a monospace font. */
export interface Piece {
  text: string
  id?: boolean
}

/** Something CAF says in a turn, in pieces, its ids apart. */
export function notePieces(note: DeepReadonly<Note>): Piece[] {
  const dropped = ", so that choice was dropped: the app's default, or else the agent's own, applies."
  switch (note.type) {
    case 'AgentChanged':
      return [
        { text: 'The agent changed by itself to ' },
        ...choicePieces(note.value.choice, note.value.name),
        { text: ', and this chat follows it.' },
      ]
    case 'NotOffered': {
      // A switch that's gone is gone on and off alike: it's named alone.
      const { choice, name } = note.value
      const what = choice.value.type === 'Switch' ? [{ text: settingText(choice) }] : choicePieces(choice, name)
      return [{ text: "The agent doesn't offer " }, ...what, { text: dropped }]
    }
    case 'NotApplied':
      return [{ text: 'The agent refused ' }, ...choicePieces(note.value.choice, note.value.name), { text: dropped }]
    default:
      return [{ text: noteText(note) }]
  }
}

/** A setting chosen, as `choiceText` names it, in pieces: an id the agent never named apart. */
function choicePieces(choice: DeepReadonly<SettingChoice>, name: string | null): Piece[] {
  const text = choiceText(choice, name)
  if (choice.value.type !== 'Choice' || name !== null) return [{ text }]
  const id = choice.value.value
  return [{ text: text.slice(0, text.length - id.length) }, { text: id, id: true }]
}

/**
 * A setting chosen, as a note names it: by `name`, the agent's name for
 * it as it last said, if it said one, else by the agent's own id: "the
 * model Sonnet 5.5", "the model sonnet", "fast mode on".
 */
export function choiceText(choice: DeepReadonly<SettingChoice>, name: string | null = null): string {
  const value = choice.value
  const said =
    value.type === 'Choice'
      ? (name ?? value.value)
      : value.type === 'Switch'
        ? value.value
          ? 'on'
          : 'off'
        : `(${tagOf(value)})`
  return choice.kind.type === 'Model' || choice.kind.type === 'Effort' || choice.kind.type === 'Fast'
    ? `${settingText(choice)} ${said}`
    : `${settingText(choice)}, ${said}`
}

/** The setting a choice is of, as a note names it: "the model", "fast mode". */
export function settingText(choice: DeepReadonly<SettingChoice>): string {
  switch (choice.kind.type) {
    case 'Model':
      return 'the model'
    case 'Effort':
      return 'the effort'
    case 'Fast':
      return 'fast mode'
    default:
      return `a setting this viewer doesn't know (${tagOf(choice.kind)})`
  }
}

/** A turn's life, as its badge says it. */
export function lifeLabel(life: DeepReadonly<TurnLife>): string {
  switch (life.type) {
    case 'Waiting':
      return 'Waiting'
    case 'Running':
      return 'Running'
    case 'Stopping':
      return 'Stopping'
    case 'Finished':
      return 'Finished'
    case 'Stopped':
      return 'Stopped'
    case 'Failed':
      return 'Failed'
    case 'CutOff':
      return 'Cut off'
    default:
      return `Unknown (${tagOf(life)})`
  }
}

/** A word on what a life means, for the badge's tooltip. */
export function lifeHint(life: DeepReadonly<TurnLife>): string {
  switch (life.type) {
    case 'Waiting':
      return 'Waiting to be sent: it goes once the turn before it ends.'
    case 'Running':
      return 'The agent is working on it.'
    case 'Stopping':
      return 'Asked to stop: waiting for the agent to.'
    case 'Finished':
      return 'The agent finished.'
    case 'Stopped':
      return 'Stopped before the agent finished.'
    case 'Failed':
      return 'It failed: see why below.'
    case 'CutOff':
      return 'Cut off: the session ended before the agent finished.'
    default:
      return "A state this viewer doesn't know."
  }
}

/** A tool's kind: an icon and its name. */
export function toolKind(kind: DeepReadonly<ToolKind>): { icon: string; name: string } {
  switch (kind.type) {
    case 'Read':
      return { icon: '📄', name: 'Read' }
    case 'Edit':
      return { icon: '✏️', name: 'Edit' }
    case 'Delete':
      return { icon: '🗑️', name: 'Delete' }
    case 'Move':
      return { icon: '↔️', name: 'Move' }
    case 'Search':
      return { icon: '🔍', name: 'Search' }
    case 'Execute':
      return { icon: '▶️', name: 'Run' }
    case 'Think':
      return { icon: '💭', name: 'Think' }
    case 'Fetch':
      return { icon: '🌐', name: 'Fetch' }
    case 'Other':
      return { icon: '🔧', name: 'Tool' }
    default:
      return { icon: '🔧', name: `Unknown kind (${tagOf(kind)})` }
  }
}

/** A tool call's status. */
export function toolStatus(status: DeepReadonly<ToolStatus>): string {
  switch (status.type) {
    case 'Pending':
      return 'Waiting to start'
    case 'Asking':
      return 'Waiting for you ↓'
    case 'Running':
      return 'Running'
    case 'Done':
      return 'Done'
    case 'Failed':
      return 'Failed'
    case 'Refused':
      return 'Refused'
    case 'Cancelled':
      return 'Cancelled'
    default:
      return `Unknown (${tagOf(status)})`
  }
}

/** What a permission option means, for its style: allow, reject or neither. */
export function optionTone(kind: DeepReadonly<OptionKind>): 'allow' | 'reject' | 'other' {
  switch (kind.type) {
    case 'AllowOnce':
    case 'AllowAlways':
      return 'allow'
    case 'RejectOnce':
    case 'RejectAlways':
      return 'reject'
    default:
      return 'other'
  }
}

/** Why the core refused something asked of it. */
export function refusedText(reason: DeepReadonly<Refused>): string {
  switch (reason.type) {
    case 'NoSuchChat':
      return 'There is no such chat.'
    case 'Closed':
      return 'The chat is archived: unarchive it first.'
    case 'NoSuchAgent':
      return 'There is no such agent.'
    case 'RelativeFolder':
      return 'The folder must be a full path, such as /home/me/project.'
    case 'Unsendable':
      return "The message can't be sent as it is."
    case 'QueueFull':
      return 'Too many messages are waiting.'
    case 'Unsupported':
      return "The agent doesn't support that."
    case 'CommandNotAlone':
      return 'A command must be sent on its own.'
    case 'NoSuchQuestion':
      return 'That question has already gone.'
    case 'WrongAnswer':
      return "That answer doesn't fit the question."
    case 'NothingToStop':
      return 'There is nothing to stop.'
    case 'NotInstallable':
      return "CAF can't install this agent: the host starts it, or it can't be installed on this machine."
    case 'AlreadyInstalled':
      return 'The agent is already installed.'
    case 'CannotSignIn':
      return "CAF can't sign in to or out of this agent now."
    case 'NotSigningIn':
      return "The agent isn't being signed in to."
    case 'NotSaved':
      return "The chat isn't saved."
    case 'Loaded':
      return 'That chat is open already, or being restored.'
    case 'BadShelf':
      return "That shelf's name can't be used."
    case 'OwnTools':
      return "CAF can't turn off this agent's own tools, so it won't run it."
    case 'NoSuchSetting':
      return "The agent doesn't offer that setting, or that choice of it."
    case 'ReservedServer':
      return "An MCP server can't be named caf, nor anything the agent would write as caf_ or starting caf__, such as caf. or caf__tools, as its tools would look like CAF's own."
    case 'SameServerName':
      return "Two of the MCP servers have names the agent would write alike, so their tools couldn't be told apart."
    default:
      return `Refused, for a reason this viewer doesn't know (${tagOf(reason)}).`
  }
}

/** Why something asked of CAF wasn't done, for any error a callback throws. */
export function errorText(error: unknown): string {
  if (error instanceof CafError) {
    const why = error.why
    switch (why.type) {
      case 'Refused':
        return refusedText(why.value)
      case 'CannotRestore':
        return `It can't be restored: ${cannotRestoreText(why.value)}`
      case 'NotAllowed':
        return "The host doesn't let this viewer do that."
      case 'Gone':
        return 'CAF has shut down: nothing was done.'
      case 'Unknown':
        return `It went in a way this viewer doesn't know (${why.value.outcome}).`
      case 'Disconnected':
        return 'The link to CAF dropped before the answer came.'
      case 'NoCommonVersion':
        return 'This viewer and CAF have no version of the wire in common.'
      case 'NoLedger':
        return 'The app keeps no record of usage, so there is none to show.'
      case 'BadQuery':
        return badQueryText(why.value)
      case 'PriceNotSet':
        return `The price couldn't be set, and prices are as they were. The system said: ${why.value}`
      default:
        return `It wasn't done (${tagOf(why)}).`
    }
  }
  return error instanceof Error ? error.message : String(error)
}

/** Why usage over a period can't be summed up. */
export function badQueryText(why: DeepReadonly<BadQuery>): string {
  switch (why.type) {
    case 'Zone':
      return `CAF doesn't know the time zone ${why.value}, so it can't say where days begin.`
    case 'Period':
      return "CAF can't sum up usage over that period."
    default:
      return `CAF can't sum up usage like that (${tagOf(why)}).`
  }
}

/** Why a saved chat can't be restored, finishing "It can't be restored: ". */
export function cannotRestoreText(why: DeepReadonly<CannotRestore>): string {
  switch (why.type) {
    case 'NotFound':
      return "it isn't on its shelf any more."
    case 'InUse':
      return 'another program has it open.'
    case 'Newer':
      return `a newer CAF saved it (in version ${why.value.version} of the format), and this one can't read it. It's kept for one that can.`
    case 'Damaged':
      return `its save is damaged: ${why.value}`
    case 'AppData':
      return `the app can't read what it saved with it: ${why.value}`
    case 'Store':
      return `it couldn't be read: ${why.value}`
    default:
      return `a reason this viewer doesn't know (${tagOf(why)}).`
  }
}

/**
 * Why something done to a chat failed, `verb` being what: as CAF SI's
 * composer tray words a restore under it that failed, *Couldn't send:* and
 * the chats page's heading for why, as a clause; anything else as
 * `errorText` does.
 */
export function couldNotText(verb: 'send' | 'unarchive', error: unknown): string {
  if (!(error instanceof CafError) || error.why.type !== 'CannotRestore') return errorText(error)
  return `Couldn't ${verb}: ${restoreClause(error.why.value)}`
}

/** Why a chat can't be restored, as CAF SI's chats page heads it, made a clause. */
function restoreClause(why: DeepReadonly<CannotRestore>): string {
  switch (why.type) {
    case 'NotFound':
      return 'this chat is gone.'
    case 'InUse':
      return 'this chat is open somewhere else.'
    case 'Newer':
      return 'it was saved by a newer version.'
    case 'Damaged':
      return "this chat's save is damaged."
    case 'AppData':
      return "this app can't read its own data on this chat."
    case 'Store':
      return "this chat couldn't be read."
    default:
      return `it couldn't be restored, for a reason this viewer doesn't know (${tagOf(why)}).`
  }
}

/**
 * Whether trying to restore a chat again may help: only once another
 * program has let it go, or the store has recovered, or for a reason this
 * viewer doesn't know. Its save is as it was, whatever the reason.
 */
export function mayRestoreAgain(why: DeepReadonly<CannotRestore>): boolean {
  switch (why.type) {
    case 'NotFound':
    case 'Newer':
    case 'Damaged':
    case 'AppData':
      return false
    default:
      return true
  }
}

/** Whether a saved chat is loaded, in a word or two. Why one failed is drawn apart. */
export function savedStateLabel(state: DeepReadonly<SavedState>): string {
  switch (state.type) {
    case 'Saved':
      return 'Saved'
    case 'Restoring':
      return 'Restoring…'
    case 'Loaded':
      return 'Loaded'
    case 'Failed':
      return "Can't be restored"
    default:
      return `Unknown (${tagOf(state)})`
  }
}

/**
 * A chat's id, short enough to tell chats apart in a list: the end of
 * its UUID, which is the random part of one CAF makes.
 */
export function shortId(chat: ChatId): string {
  return `#${chat.replaceAll('-', '').slice(-6)}`
}

/** The last part of a path: the folder's own name. */
export function folderName(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part !== '')
  return parts.at(-1) ?? path
}

/** A number of turns: `1 turn`, `3 turns`. */
export function turnCount(turns: number): string {
  return turns === 1 ? '1 turn' : `${turns} turns`
}

/** A number of bytes, roughly, in MB or GB (powers of 1000, as downloads are sized). */
export function bytes(count: number): string {
  if (!Number.isFinite(count) || count < 0) return 'an unknown size'
  if (count >= 1e9) return `${(count / 1e9).toFixed(1)} GB`
  if (count >= 1e6) return `${Math.round(count / 1e6)} MB`
  return 'less than 1 MB'
}

/** How far an install has got, as a share from 0 to 1. */
export function installed(done: number, size: number): number {
  if (!(size > 0) || !(done > 0)) return 0
  return Math.min(1, done / size)
}

/** Whether an agent is installed, in a few words. */
export function installLabel(state: DeepReadonly<InstallState>): string {
  switch (state.type) {
    case 'Host':
      return 'Started by the app'
    case 'Unknown':
      return 'Checking…'
    case 'Missing':
      return 'Not installed'
    case 'Installing':
      return 'Installing'
    case 'Installed':
      return `Installed, version ${state.value.version}`
    case 'Cannot':
      return "Can't install"
    default:
      return `Unknown (${tagOf(state)})`
  }
}

/** Why an agent can't be installed, finishing "It can't be installed: ". */
export function cannotText(why: DeepReadonly<CannotInstall>): string {
  switch (why.type) {
    case 'Node':
      return why.value.has === null
        ? `it needs Node ${why.value.needs} or newer, and this machine has no Node.`
        : `it needs Node ${why.value.needs} or newer, and this machine has Node ${why.value.has}.`
    case 'Npm':
      return 'it needs npm, and this machine has none.'
    case 'Platform':
      return "it isn't made for this machine's system or processor."
    case 'NoRecipe':
      return 'CAF has no recipe for installing it: the app starts it itself.'
    case 'Failed':
      return failedText(why.value)
    default:
      return `a reason this viewer doesn't know (${tagOf(why)}).`
  }
}

/** Why an install failed, finishing "It can't be installed: ". */
export function failedText(why: DeepReadonly<InstallFailure>): string {
  switch (why.type) {
    case 'Offline':
      return 'the last try failed because the network was out of reach.'
    case 'Corrupt':
      return "the last try failed: what was downloaded wasn't what CAF expected."
    case 'NoSpace':
      return 'the last try failed: the disk is full.'
    case 'Stopped':
      return 'the last try was stopped.'
    case 'Patch':
      // Trying again downloads it afresh, which mends an earlier install
      // someone changed by hand; the same patch failing on a fresh
      // download is CAF's own, fixed by a newer app.
      return `the last try failed, as CAF couldn't patch what it installed: ${why.value}. If trying again fails the same way, this app needs updating.`
    case 'Other':
      return `the last try failed: ${why.value}`
    default:
      return `the last try failed, for a reason this viewer doesn't know (${tagOf(why)}).`
  }
}

/** Whether trying to install again may help: only after a failed try. */
export function canRetry(state: DeepReadonly<InstallState>): boolean {
  return state.type === 'Cannot' && state.value.type === 'Failed'
}

/**
 * Whether an agent that can't be installed may be once the user changes
 * the machine, such as by installing Node, so it's worth CAF looking
 * again: Check again.
 */
export function canCheckAgain(state: DeepReadonly<InstallState>): boolean {
  return state.type === 'Cannot' && (state.value.type === 'Node' || state.value.type === 'Npm')
}

/** Whether an agent is signed in, in a few words. */
export function signInLabel(state: DeepReadonly<SignInState>): string {
  switch (state.type) {
    case 'Unknown':
      return 'Sign-in not known yet'
    case 'SignedOut':
      return 'Signed out'
    case 'SigningIn':
      return 'Signing in'
    case 'SignedIn':
      return `Signed in${signedInAs(state.value)}`
    default:
      return `Unknown (${tagOf(state)})`
  }
}

/** How an agent is signed in, finishing "Signed in". */
function signedInAs(how: DeepReadonly<SignedInAs>): string {
  switch (how.type) {
    case 'Account':
      return ' with an account'
    case 'ApiKey':
      return ' with an API key'
    case 'Gateway':
      return ' through a gateway'
    case 'Unknown':
      return ''
    default:
      return ` (${tagOf(how)})`
  }
}

/**
 * A sign-in link, if it's one to open: an https address, and nothing
 * else (`javascript:`, `data:`, `http:`). CAF has already checked its
 * site against the agent's profile; this is the view's own check.
 */
export function signInUrl(url: string | null): URL | null {
  if (url === null) return null
  try {
    const parsed = new URL(url)
    return parsed.protocol === 'https:' ? parsed : null
  } catch {
    return null
  }
}

/**
 * Why CAF couldn't learn what an agent offers, as CAF SI's composer page
 * words it, after "CAF couldn't learn which models and settings Claude
 * offers.". What the system or the agent said is apart:
 * `learnFailureSaid`.
 */
export function learnFailureText(why: DeepReadonly<LearnFailure>, agent: string): string {
  switch (why.type) {
    case 'NotInstalled':
      return `${agent} isn't installed.`
    case 'NotLookedYet':
      return `CAF hadn't checked yet whether ${agent} is installed.`
    case 'SigningIn':
      return `${agent} was being signed in to.`
    case 'SignInNeeded':
      return `${agent} wants you to sign in first.`
    case 'CouldNotStart':
      return `${agent} couldn't be started.`
    case 'Refused':
      return `${agent} refused to open a chat.`
    case 'StartTimedOut':
      return `${agent} didn't start in time.`
    case 'OpenTimedOut':
      return `${agent} didn't open a chat in time.`
    case 'Unreadable':
      return `${agent}'s answer made no sense.`
    case 'Restarted':
      return `${agent} was restarted.`
    case 'Stopped':
      return `${agent} stopped.`
    case 'ShutDown':
      return 'The app was closing.'
    case 'Incompatible':
      return `This version of ${agent} can't talk to this app.`
    case 'OwnTools':
      return `${agent} can't be used: its own tools can't be turned off.`
    default:
      return `The reason is one this viewer doesn't know (${tagOf(why)}).`
  }
}

/**
 * What the system said (`CouldNotStart`) or the agent said (`Refused`) of
 * why CAF couldn't learn what it offers, to be shown as theirs, if either
 * did.
 */
export function learnFailureSaid(why: DeepReadonly<LearnFailure>): { by: 'system' | 'agent'; text: string } | null {
  if (why.type === 'CouldNotStart' && why.value.error !== '') return { by: 'system', text: why.value.error }
  if (why.type === 'Refused' && why.value.message !== '') return { by: 'agent', text: why.value.message }
  return null
}

/**
 * Whether learning what an agent offers again could go otherwise: not
 * while the app is closing, nor for an agent CAF can't use.
 */
export function mayLearnAgain(why: DeepReadonly<LearnFailure>): boolean {
  return why.type !== 'ShutDown' && why.type !== 'Incompatible' && why.type !== 'OwnTools'
}
