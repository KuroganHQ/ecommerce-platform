---
title: Change the footer
description: Change a file of a theme, check it and publish it.
---

The theme is the source code of the shop's pages: Astro files, a few islands in Solid, and Tailwind classes. At the end of this page the footer of your shop has a new line.

You need to be an owner or an admin of the shop. Customers see nothing until you publish.

## 1. Open the code

In the admin go to **Online store → Theme code**. Open the file `src/components/Footer.astro`: write its name into **Search in files**, or find it in the tree.

## 2. Add the line

Find `<div class="bg-panel-deep">`, the last block of the file. Add this line right after it:

```astro
<p class="container-shop pt-6 text-panel-ink">Handmade in Brno since 2009</p>
```

`container-shop` keeps the text in line with the rest of the page. `text-panel-ink` is a colour of the theme that can be read on the footer.

## 3. Check it

Click **Check**. It can take half a minute. You see the problems, or **No problem found**.

## 4. Save a version

Click **Save as a version** and write what you changed. The platform builds the theme and [checks it](/themes/checks/). This usually takes one to three minutes. You can leave the page.

## 5. Look and publish

When the version has passed the checks, click **Preview**. If you like it, click **Publish**. You find both also under **Online store → Theme**.

Something wrong? On the page **Theme** open **Version history**. The actions of an earlier version have **Go back to this version**.

## Which way to change the code

Every way ends the same: a new version, the checks, a preview, and a person who publishes it.

| Way | Good for |
|---|---|
| [The code editor](/themes/code-editor/) | a small change, nothing to install |
| [A GitHub repository](/themes/github/) | your own editor, history, several people |
| [An archive](/themes/files/#send-an-archive), or [single files](/reference/themes/#save-changed-files-as-a-new-version) over the API | your own build script |

You cannot run a theme on your own computer: its packages are not public. Use **Check** and the preview.

## Next

- [Make a component](/themes/components/): a new kind of section that the shop fills in itself.
- [What is in a theme](/themes/files/)
- [Rules and checks](/themes/checks/)
