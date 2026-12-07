// The user's skills: what the composer offers as they type `/`, and how a
// message that ran one is marked. CAF decides what runs: a message that
// starts with `/name`, after any white space, for a skill of the chat's
// the user may run, runs it, and anything else is sent as plain text. The
// view only helps the user type it, and shows what CAF said it ran.

import type { DeepReadonly, SkillInfo } from '@clackatoo/caf'

/** The skills the composer offers: those the user may run that can be used, in the order given. */
export function offered(skills: readonly DeepReadonly<SkillInfo>[]): DeepReadonly<SkillInfo>[] {
  return skills.filter((skill) => skill.user_invocable && skill.problem === null)
}

/**
 * The name typed so far, if the message is only a slash and the start of
 * a name, after any white space: then the menu opens. Null for anything
 * else, such as a slash later on, or a name followed by a space.
 */
export function slashTyped(text: string): string | null {
  return /^\s*\/([^\s/]*)$/.exec(text)?.[1] ?? null
}

/**
 * The skills offered (`offered`) whose names start with `typed`, then
 * those that hold it elsewhere, each in the order given. Names are
 * lowercase, so what's typed is too.
 */
export function matching(skills: readonly DeepReadonly<SkillInfo>[], typed: string): DeepReadonly<SkillInfo>[] {
  const wanted = typed.toLowerCase()
  const each = offered(skills)
  return [
    ...each.filter((skill) => skill.name.startsWith(wanted)),
    ...each.filter((skill) => !skill.name.startsWith(wanted) && skill.name.includes(wanted)),
  ]
}

/** The message with `/name ` in place of the slash and what was typed after it, the white space before kept. */
export function withSkill(text: string, name: string): string {
  const before = /^\s*/.exec(text)![0]
  return `${before}/${name} `
}

/**
 * A message that ran `skill`, split at its `/name`, as CAF found it there:
 * what's before (white space), the `/name` itself, and the rest. Null if
 * the text doesn't start so, such as one an app sent another way.
 */
export function skillCommand(text: string, skill: string): { before: string; command: string; after: string } | null {
  const found = /^(\s*)(\/\S+)/.exec(text)
  if (found === null || found[2] !== `/${skill}`) return null
  return { before: found[1]!, command: found[2], after: text.slice(found[0].length) }
}
