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
| `src/`, `public/`, `theme.tokens.json`, `checks/<name>.spec.ts` | yours, except [the two files in `src/theme/`](/themes/files/#files-of-the-platform) |
| everything else | belongs to the platform, read only |
| a text file | at most {{themes.textFile}} |
| a picture or a font that you upload | into `public/`, at most {{themes.mediaFile}} for each file: {{media}}. A theme from GitHub or from an archive can have them in `src/` too, as the default theme has its fonts |
| one save | at most {{themes.save}}. A picture or a font counts for a third more here than its size |
| the whole theme | at most {{themes.files}} files, {{themes.unpacked}}, and {{themes.packed}} packed |

You cannot delete `theme.tokens.json`, the [sections that have to stay](/themes/checks/#files-that-have-to-stay), nor `src/sections/component.astro`. A page that is missing is a problem in **Check**.

## When the shop changed in the meantime

Somebody can publish another version, or change colours and fonts, after you opened the files. When your files do not have what is new, the editor does not save. It asks you:

- **Move my changes to version ...** puts your files into the version that is in the shop now. It moves whole files. Where both of you changed the same file, yours replaces theirs, and the editor names the file. Before you save, put their part back. For a file that you edited, copy your edits, choose **Undo my changes** and write them into the current text. For a file that you deleted, choose **Bring back** and look at the current copy. If the other person deleted a file you edited, it appears as a new file after the move. Choose **Delete** to keep their deletion.
- **Save without what is new** makes a version from the one you started with. When it is published, what the others changed is gone from the shop.

When the version you work in already contains the one in the shop, the editor saves without asking. It stops only when the same file changed on both sides.

When you open an older version yourself, a note above the files says that they do not have what is new. When you choose a different version while you have a draft, the editor asks whether to go on with the draft or throw it away.

## With the keyboard

`Tab` indents. To leave the editor press `Escape` and then `Tab`.
