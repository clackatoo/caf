---
name: summarise
description: Summarise a file, or some text, in a few plain sentences, and say how many words the summary has. Use it when asked for a summary or the gist of something.
argument-hint: "[file or text]"
---

# Summarise

Summarise $ARGUMENTS for someone who hasn't read it.

1. If it names a file, read the file first.
2. Write the summary as the house style in ${SKILL_DIR}/style.md says.
3. Count the summary's words with the word_count tool, and end with the
   count, as "(12 words)".
