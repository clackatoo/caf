<script lang="ts">
  // Where the user writes. Enter sends, Shift+Enter starts a new line.
  // While a turn runs, a message sent waits behind it (CAF queues it), so
  // Send stays on; Stop stops the running turn. Beside the buttons, the
  // app may put something of the chat's: the context ring.
  //
  // Typing `/` at the start of a message opens a menu of the chat's skills
  // the user may run, narrowing as the name is typed: the arrows move in
  // it, Enter or Tab puts the one chosen in the box, and Escape closes it
  // until the text changes. CAF runs the skill as the message is sent.
  import type { DeepReadonly, SkillInfo } from '@clackatoo/caf'
  import type { Snippet } from 'svelte'
  import { attempt } from './actions.ts'
  import { matching, slashTyped, withSkill } from './slash.ts'
  import { couldNotText, errorText } from './words.ts'

  let {
    running,
    stopping,
    disabled,
    send,
    stop,
    beside,
    skills = [],
  }: {
    /** A turn is running, so a message would wait, and Stop is on. */
    running: boolean
    /** The running turn has been asked to stop. */
    stopping: boolean
    /** Nothing can be sent: looking back, or the host doesn't let this viewer act. */
    disabled: boolean
    send: (text: string) => Promise<unknown> | void
    stop: () => Promise<unknown> | void
    /** Drawn before the buttons, and never disabled: it only shows. */
    beside?: Snippet | undefined
    /** The chat's skills, as CAF last said: those the user may run are offered as they type `/`. */
    skills?: readonly DeepReadonly<SkillInfo>[] | undefined
  } = $props()

  /** The id the menu's options are named by, for `aria-activedescendant`. */
  const uid = $props.id()
  const menuId = `${uid}-skills`

  let text = $state('')
  let sending = $state(false)
  let problem = $state<string | null>(null)
  /** The text the menu was closed at with Escape: it stays closed until the text changes. */
  let dismissed = $state<string | null>(null)
  /** The skill chosen in the menu, by its name, so it stays chosen as the skills are said again: none for the first. */
  let chosenName = $state<string | null>(null)
  /** The menu's list, to scroll the one chosen into view. */
  let list = $state<HTMLElement>()

  /** The name typed after the `/`, if the menu may open. */
  const typed = $derived(slashTyped(text))
  /** The skills the menu shows: none unless the user can write, and is typing a `/name`. */
  const menu = $derived.by(() => {
    if (disabled || typed === null || dismissed === text) return []
    return matching(skills, typed)
  })
  /** The option chosen, by its place: the one of that name, or else the first. */
  const chosen = $derived(Math.max(0, menu.findIndex((skill) => skill.name === chosenName)))
  // What's typed narrows the menu afresh, from its first.
  $effect.pre(() => {
    void typed
    chosenName = null
  })

  /** Chooses the option at `at`. */
  function choose(at: number) {
    chosenName = menu[at]?.name ?? null
  }

  /** Where the one chosen was last shown, to scroll to it only when it moves. */
  let shownAt = -1
  // The one chosen is scrolled into view whenever it moves, by the arrows
  // or as the skills are said again; and the choice goes with its skill,
  // so it doesn't come back with it.
  $effect(() => {
    const at = menu.findIndex((skill) => skill.name === chosenName)
    if (chosenName !== null && at < 0) {
      chosenName = null
      return
    }
    // Not every browser-like place lays out: jsdom has none.
    if (at >= 0 && at !== shownAt) list?.children[at]?.scrollIntoView?.({ block: 'nearest' })
    shownAt = at
  })

  /** Puts `name` in the box in place of what was typed, for the user to give it what it takes. */
  function pick(name: string) {
    text = withSkill(text, name)
    dismissed = null
  }

  async function submit() {
    const message = text
    if (disabled || sending || message.trim() === '') return
    sending = true
    problem = null
    text = ''
    const error = await attempt(() => send(message))
    sending = false
    if (error !== null) {
      problem = couldNotText('send', error)
      // Give it back, unless the user has started another.
      if (text === '') text = message
    }
  }

  async function halt() {
    if (disabled || stopping) return
    problem = null
    const error = await attempt(stop)
    if (error !== null) problem = errorText(error)
  }

  function onkeydown(event: KeyboardEvent) {
    if (menu.length > 0 && !event.isComposing) {
      switch (event.key) {
        case 'ArrowDown':
          event.preventDefault()
          choose((chosen + 1) % menu.length)
          return
        case 'ArrowUp':
          event.preventDefault()
          choose((chosen + menu.length - 1) % menu.length)
          return
        case 'Enter':
        case 'Tab':
          if (event.shiftKey) break
          event.preventDefault()
          pick(menu[chosen]!.name)
          return
        case 'Escape':
          event.preventDefault()
          dismissed = text
          return
      }
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault()
      void submit()
    }
  }
</script>

<form
  class="composer"
  onsubmit={(event) => {
    event.preventDefault()
    void submit()
  }}
>
  {#if problem !== null}<div class="problem" role="alert">{problem}</div>{/if}
  <!-- Said to screen readers as the menu opens and narrows: the box keeps the focus. -->
  <div class="hidden" aria-live="polite">
    {menu.length > 0 ? `${menu.length} ${menu.length === 1 ? 'skill' : 'skills'}: ↑ ↓ to choose, Enter to pick` : ''}
  </div>
  {#if menu.length > 0}
    <ul class="skills" id={menuId} role="listbox" aria-label="Skills" bind:this={list}>
      {#each menu as skill, n (skill.name)}
        <!-- The keys are the box's: a click chooses, keeping the focus there. -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <li
          id="{menuId}-{n}"
          role="option"
          aria-selected={n === chosen}
          onmousedown={(event) => event.preventDefault()}
          onclick={() => pick(skill.name)}
        >
          <span class="name">/{skill.name}</span>
          {#if skill.argument_hint !== null}<span class="hint">{skill.argument_hint}</span>{/if}
          <span class="description">{skill.description}</span>
        </li>
      {/each}
    </ul>
  {/if}
  <div class="row">
    <textarea
      bind:value={text}
      {onkeydown}
      {disabled}
      rows="2"
      aria-label="Message"
      aria-autocomplete={skills.length > 0 ? 'list' : undefined}
      aria-controls={menu.length > 0 ? menuId : undefined}
      aria-activedescendant={menu.length > 0 ? `${menuId}-${chosen}` : undefined}
      placeholder={disabled ? '' : running ? 'Message: it waits for the running turn' : 'Message'}
    ></textarea>
    {@render beside?.()}
    <div class="buttons">
      <button type="submit" class="send" disabled={disabled || sending || text.trim() === ''}>Send</button>
      {#if running}
        <button type="button" class="stop" disabled={disabled || stopping} onclick={halt}>
          {stopping ? 'Stopping…' : 'Stop'}
        </button>
      {/if}
    </div>
  </div>
</form>

<style>
  .composer {
    padding: 0.6em 0.9em 0.8em;
    border-top: 1px solid var(--caf-border);
    background: var(--caf-bg);
  }
  .row {
    display: flex;
    gap: 0.5em;
    align-items: flex-end;
  }
  textarea {
    flex: 1;
    resize: vertical;
    min-height: 2.6em;
    max-height: 16em;
    font: inherit;
    padding: 0.5em 0.7em;
    border-radius: 8px;
    border: 1px solid var(--caf-border);
    background: var(--caf-bg);
    color: var(--caf-text);
  }
  textarea:focus {
    outline: 2px solid var(--caf-accent);
    outline-offset: -1px;
  }
  .buttons {
    display: flex;
    flex-direction: column;
    gap: 0.3em;
  }
  button {
    font: inherit;
    padding: 0.4em 1em;
    border-radius: 6px;
    border: 1px solid var(--caf-border);
    background: var(--caf-bg);
    color: var(--caf-text);
    cursor: pointer;
  }
  .send {
    background: var(--caf-accent);
    border-color: var(--caf-accent);
    color: var(--caf-accent-text);
  }
  .stop {
    border-color: var(--caf-error);
    color: var(--caf-error);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .problem {
    color: var(--caf-error);
    font-size: 0.9em;
    margin-bottom: 0.4em;
  }
  /* Said to screen readers only. */
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .skills {
    list-style: none;
    margin: 0 0 0.4em;
    padding: 0.25em;
    max-height: 14em;
    overflow-y: auto;
    border: 1px solid var(--caf-border);
    border-radius: 8px;
    background: var(--caf-panel);
  }
  .skills li {
    display: flex;
    gap: 0.6em;
    align-items: baseline;
    padding: 0.3em 0.55em;
    border-radius: 5px;
    cursor: pointer;
  }
  .skills li[aria-selected='true'] {
    background: var(--caf-inset);
    box-shadow: inset 2px 0 0 var(--caf-accent);
  }
  .skills .name {
    font-family: var(--caf-mono);
    white-space: nowrap;
  }
  .skills .hint {
    font-family: var(--caf-mono);
    font-size: 0.9em;
    color: var(--caf-muted);
    white-space: nowrap;
  }
  .skills .description {
    flex: 1;
    min-width: 0;
    color: var(--caf-muted);
    font-size: 0.9em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
