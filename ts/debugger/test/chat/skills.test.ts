// Skills in the chat view: the composer's menu of the chat's skills as the
// user types `/`, a message that ran a skill marked in the transcript, and
// the model's Skill call drawn as a step of its own.

import { cleanup, fireEvent, screen } from '@testing-library/svelte'
import { afterEach, describe, expect, it } from 'vitest'
import type { SkillInfo, SkillProblem, ToolCall } from '@clackatoo/caf'
import { matching, offered, skillCommand, slashTyped, withSkill } from '../../src/chat/slash.ts'
import { skillProblemText } from '../../src/chat/words.ts'
import { chat, draw, item, turn } from './build.ts'

afterEach(cleanup)

function skill(name: string, more: Partial<SkillInfo> = {}): SkillInfo {
  return {
    name,
    description: `The ${name} skill.`,
    argument_hint: null,
    user_invocable: true,
    model_invocable: true,
    source: { type: 'Embedded' },
    problem: null,
    ...more,
  }
}

/** A chat's skills: two the user may run, and three they may not. */
const SKILLS = [
  skill('review', { argument_hint: '[file]', description: 'Review the code.' }),
  skill('notes', { user_invocable: false }),
  skill('release', { model_invocable: false, description: 'Cut a release.' }),
  skill('broken', { problem: { type: 'NoDescription' } }),
  skill('preview'),
]

function text(element: Element | null): string {
  return (element?.textContent ?? '').replace(/\s+/g, ' ').trim()
}

describe('what the composer offers', () => {
  it('is the skills the user may run that can be used, in the order given', () => {
    expect(offered(SKILLS).map((each) => each.name)).toStrictEqual(['review', 'release', 'preview'])
  })

  it('opens on a message that is only a slash and the start of a name, after any white space', () => {
    expect(slashTyped('/')).toBe('')
    expect(slashTyped('/rev')).toBe('rev')
    expect(slashTyped('  \n/rev')).toBe('rev')
    expect(slashTyped('/review ')).toBeNull()
    expect(slashTyped('/review src')).toBeNull()
    expect(slashTyped('Use /review')).toBeNull()
    expect(slashTyped('//')).toBeNull()
    expect(slashTyped('')).toBeNull()
  })

  it('matches names starting with what was typed first, then those holding it', () => {
    expect(matching(SKILLS, '').map((each) => each.name)).toStrictEqual(['review', 'release', 'preview'])
    expect(matching(SKILLS, 're').map((each) => each.name)).toStrictEqual(['review', 'release', 'preview'])
    expect(matching(SKILLS, 'view').map((each) => each.name)).toStrictEqual(['review', 'preview'])
    expect(matching(SKILLS, 'Rev').map((each) => each.name)).toStrictEqual(['review', 'preview'])
    expect(matching(SKILLS, 'notes')).toStrictEqual([])
    expect(matching(SKILLS, 'xyz')).toStrictEqual([])
  })

  it('puts the name chosen in place of what was typed, keeping the white space before it', () => {
    expect(withSkill('/rev', 'review')).toBe('/review ')
    expect(withSkill('\n  /', 'release')).toBe('\n  /release ')
  })
})

describe('the composer, with skills', () => {
  function box(): HTMLTextAreaElement {
    return screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement
  }
  const options = () => screen.queryAllByRole('option')

  it('offers none until the user types a slash', async () => {
    draw(chat(), { skills: SKILLS })
    expect(screen.queryByRole('listbox')).toBeNull()
    await fireEvent.input(box(), { target: { value: 'Hello /' } })
    expect(screen.queryByRole('listbox')).toBeNull()
  })

  it('lists those the user may run, each with its hint and description, the first chosen', async () => {
    draw(chat(), { skills: SKILLS })
    await fireEvent.input(box(), { target: { value: '/' } })
    expect(screen.getByRole('listbox', { name: 'Skills' })).toBeTruthy()
    expect(options().map(text)).toStrictEqual(['/review [file] Review the code.', '/release Cut a release.', '/preview The preview skill.'])
    expect(options().map((each) => each.getAttribute('aria-selected'))).toStrictEqual(['true', 'false', 'false'])
    expect(box().getAttribute('aria-activedescendant')).toBe(options()[0]!.id)
  })

  it('narrows as the name is typed, and goes once nothing matches', async () => {
    draw(chat(), { skills: SKILLS })
    await fireEvent.input(box(), { target: { value: '/vie' } })
    expect(options().map(text).map((each) => each.split(' ')[0])).toStrictEqual(['/review', '/preview'])
    await fireEvent.input(box(), { target: { value: '/viewer' } })
    expect(screen.queryByRole('listbox')).toBeNull()
  })

  it('moves with the arrows, and Enter puts the one chosen in the box, sending nothing', async () => {
    const { actions } = draw(chat(), { skills: SKILLS })
    await fireEvent.input(box(), { target: { value: '/' } })
    await fireEvent.keyDown(box(), { key: 'ArrowDown' })
    await fireEvent.keyDown(box(), { key: 'ArrowDown' })
    await fireEvent.keyDown(box(), { key: 'ArrowDown' })
    expect(options().map((each) => each.getAttribute('aria-selected'))).toStrictEqual(['true', 'false', 'false'])
    await fireEvent.keyDown(box(), { key: 'ArrowUp' })
    expect(options().map((each) => each.getAttribute('aria-selected'))).toStrictEqual(['false', 'false', 'true'])
    await fireEvent.keyDown(box(), { key: 'Enter' })
    expect(box().value).toBe('/preview ')
    expect(screen.queryByRole('listbox')).toBeNull()
    expect(actions.send).not.toHaveBeenCalled()
    // The menu gone, Enter sends, as typed.
    await fireEvent.input(box(), { target: { value: '/preview the docs' } })
    await fireEvent.keyDown(box(), { key: 'Enter' })
    expect(actions.send).toHaveBeenCalledWith({ parts: [{ type: 'Text', value: '/preview the docs' }] })
  })

  it('Tab chooses too, and so does a click', async () => {
    draw(chat(), { skills: SKILLS })
    await fireEvent.input(box(), { target: { value: '/re' } })
    await fireEvent.keyDown(box(), { key: 'Tab' })
    expect(box().value).toBe('/review ')
    await fireEvent.input(box(), { target: { value: '/' } })
    await fireEvent.click(options()[1]!)
    expect(box().value).toBe('/release ')
  })

  it('Escape closes it until the text changes, and Enter then sends what was typed', async () => {
    const { actions } = draw(chat(), { skills: SKILLS })
    await fireEvent.input(box(), { target: { value: '/re' } })
    await fireEvent.keyDown(box(), { key: 'Escape' })
    expect(screen.queryByRole('listbox')).toBeNull()
    await fireEvent.input(box(), { target: { value: '/rel' } })
    expect(options()).toHaveLength(1)
    await fireEvent.keyDown(box(), { key: 'Escape' })
    await fireEvent.keyDown(box(), { key: 'Enter' })
    expect(actions.send).toHaveBeenCalledWith({ parts: [{ type: 'Text', value: '/rel' }] })
  })

  it('offers nothing while the user may not write, nor for a chat with no skills it can offer', async () => {
    draw(chat(), { skills: SKILLS, readOnly: true })
    await fireEvent.input(box(), { target: { value: '/' } })
    expect(screen.queryByRole('listbox')).toBeNull()
    cleanup()
    draw(chat(), { skills: [skill('notes', { user_invocable: false })] })
    await fireEvent.input(box(), { target: { value: '/' } })
    expect(screen.queryByRole('listbox')).toBeNull()
    cleanup()
    draw(chat())
    await fireEvent.input(box(), { target: { value: '/' } })
    expect(screen.queryByRole('listbox')).toBeNull()
  })
})

describe('a message that ran a skill', () => {
  const ran = (typed: string, skill: string | null) =>
    turn({ starter: { type: 'User', value: { parts: [{ type: 'Text', value: typed }], skill } } })

  it('is split at its /name, white space before it kept', () => {
    expect(skillCommand('/review src/a.rs', 'review')).toStrictEqual({ before: '', command: '/review', after: ' src/a.rs' })
    expect(skillCommand('  /review', 'review')).toStrictEqual({ before: '  ', command: '/review', after: '' })
    expect(skillCommand('/reviewer', 'review')).toBeNull()
    expect(skillCommand('Please /review', 'review')).toBeNull()
  })

  it('is drawn as typed, its /name marked as the skill it ran', () => {
    const { container } = draw(chat({ turns: [ran('/review src/a.rs', 'review')] }))
    const message = container.querySelector('.message')!
    expect(text(message)).toBe('/review src/a.rs')
    const mark = message.querySelector('.skill')!
    expect(text(mark)).toBe('/review')
    expect(mark.getAttribute('title')).toBe('Ran the review skill: the agent was sent its instructions with this message')
  })

  it('without a skill, a /word is plain text', () => {
    const { container } = draw(chat({ turns: [ran('/review src/a.rs', null)] }))
    expect(container.querySelector('.message .skill')).toBeNull()
    expect(text(container.querySelector('.message'))).toBe('/review src/a.rs')
  })

  it('whose text doesn\'t start with its /name is still marked, beside it', () => {
    const { container } = draw(chat({ turns: [ran('something else', 'review')] }))
    expect(text(container.querySelector('.message'))).toBe('something else')
    expect(text(container.querySelector('.ran-skill'))).toBe('Ran /review')
  })
})

describe("the model's Skill call", () => {
  it('is a step of its own, named for using a skill, not as a read', () => {
    const use: ToolCall = {
      title: 'Use skill review',
      kind: { type: 'Read' },
      status: { type: 'Done' },
      origin: { type: 'Caf', value: { type: 'Skill' } },
      action: { type: 'UseSkill', value: { skill: 'review' } },
      input: { skill: 'review', args: 'src/a.rs' },
      input_cut: null,
      result: [{ type: 'Text', value: { text: 'Base directory for this skill: /skills/review\n\nReview it.', cut: null } }],
      locations: [],
      locations_cut: 0,
      decision: { type: 'NotAsked' },
      app: null,
      stopped_by: null,
      job: null,
    }
    const { container } = draw(chat({ turns: [turn({ items: [item({ type: 'Tool', value: use })] })] }))
    const row = container.querySelector('details.tool') as HTMLDetailsElement
    row.open = true
    expect(text(row.querySelector('.title'))).toBe('Use skill review')
    expect(row.querySelector('.icon')!.getAttribute('title')).toBe('Use a skill')
    expect(text(row.querySelector('.kind'))).toBe('Use a skill')
    expect(text(row.querySelector('.result'))).toContain('Base directory for this skill')
  })
})

describe('why a skill can\'t be used', () => {
  it("is said in the core's words (SkillProblem::words), as a sentence", () => {
    const said: [SkillProblem, string][] = [
      [{ type: 'BadName' }, "its name isn't one: 1 to 64 lowercase letters, digits and hyphens, with no hyphen first, last or twice in a row."],
      [{ type: 'NameMismatch', value: { folder: 'reviews' } }, "its name isn't its folder's, `reviews`."],
      [{ type: 'NoDescription' }, 'it has no description.'],
      [{ type: 'DescriptionTooLong' }, 'its description is longer than 1024 characters.'],
      [{ type: 'TooBig' }, "it's too big: a SKILL.md may be at most 64 KiB, and a skill built into the app 16 MiB."],
      [{ type: 'Unsupported', value: 'allowed-tools' }, "it uses `allowed-tools`, which CAF doesn't support."],
      [{ type: 'ShellLines' }, "it runs shell commands as it's loaded, which CAF doesn't support."],
      [{ type: 'NumberedArguments' }, "it takes its arguments by number ($ARGUMENTS[N]), which CAF doesn't support."],
      [{ type: 'BadFrontmatter', value: 'mapping values are not allowed here' }, "its frontmatter can't be read: mapping values are not allowed here."],
      [{ type: 'Unreadable', value: 'Permission denied (os error 13)' }, "its SKILL.md can't be read: Permission denied (os error 13)."],
      [{ type: 'Missing' }, "it can't be found."],
      [{ type: 'TooSlow', value: { ms: 3000 } }, 'it took longer than 3 s to load.'],
      [{ type: 'TooSlow', value: { ms: 1500 } }, 'it took longer than 1.5 s to load.'],
    ]
    for (const [problem, words] of said) expect(skillProblemText(problem)).toBe(words)
  })
})
