---
title: The code editor
description: What the editor in the admin can do and which files it takes.
---

The editor is in the admin under **Online store → Theme code**. It opens the version that is in the shop. You can choose another one above the files. Only owners and admins can open it. On a phone you can only read the code.

## What you can do

- **Search in files** looks through the text files of the theme.
- **New** makes a component or a file, or uploads a picture or a font.
- **Check** looks for mistakes without saving. A click on a problem takes you to its place.
- **Save as a version** keeps the changes and starts the [checks](/themes/checks/).

Changes that you did not save stay in this browser, also after a reload. Another browser does not have them.

## Files

| What | Rule |
|---|---|
| `src/`, `public/`, `theme.tokens.json`, `checks/<name>.spec.ts` | yours, except the two files in `src/theme/` |
| everything else | belongs to the platform, read only |
| a text file | at most {{themes.textFile}} |
| a picture or a font | only in `public/`, at most {{themes.mediaFile}}: {{media}} |
| the whole theme | at most {{themes.packed}} packed. A save over that is refused |

You cannot delete `theme.tokens.json`, nor the sections that [have to stay](/themes/checks/#what-code-must-not-do). A page that is missing is a problem in **Check**.

## When the shop changed in the meantime

Somebody can publish another version, or change the look, while you work. The editor then does not save, so that nothing of theirs is lost. You can move your changes to the version that is in the shop now, or save without what is new. After moving, it names the files that both of you changed.

## With the keyboard

`Tab` indents. To leave the editor press `Escape` and then `Tab`.
