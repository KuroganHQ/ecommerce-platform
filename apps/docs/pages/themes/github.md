---
title: Connect a GitHub repository
description: Work on the theme in your own editor. A push becomes a version of the shop.
---

After you connect a repository, a push to its branch becomes a version of the theme. A push never publishes anything. A person in the shop does.

If an owner or an admin sees no card **Code on GitHub** on the page **Theme**, the platform you use does not have this switched on.

## 1. Connect

You need to be an owner or an admin of the shop, and to be allowed to push to the repository.

1. Create a repository on GitHub. It can be empty.
2. In the admin go to **Online store → Theme**, open **Code on GitHub** and click **Continue to GitHub**.
3. On GitHub choose which repositories the platform may see.
4. Back in the admin choose the repository and the branch, and click **Connect**.

If the branch has no theme yet, the platform puts the present theme of the shop there. Otherwise it makes a new version from what the branch holds. Nothing changes for customers.

If the rules of the branch forbid the platform to write to it, the page **Code on GitHub** says so. Allow it on GitHub and click **Read now**.

## 2. Make a change

```bash
git clone git@github.com:YOUR_NAME/YOUR_REPOSITORY.git theme
cd theme
# change src/components/Footer.astro
git commit -am "Footer: where we make things"
git push
```

## 3. Watch it

The commit on GitHub gets a status with a link:

| Status | Means |
|---|---|
| pending | The version is being built and [checked](/themes/checks/), or waits until other versions are. |
| failure | The version did not pass, or the files are not a theme. The text says why. |
| success | The version passed. Open the link, look at the preview and publish it. |

## What is read

- `src/`, `public/`, `checks/`, `theme.tokens.json`, `package.json`, `astro.config.mjs` and `tsconfig.json`. The last three have to stay as the platform made them.
- Anything else, such as `README.md` or `.github/`, is left alone. It still counts for the limits, which are those of [an archive](/themes/files/#send-an-archive).
- The platform reads what the branch holds at that moment. When you push several times quickly, it can leave out the commits in between.

## When a version is published in the admin

A version can also come from the code editor, or somebody goes back to an earlier one. After it is published, it goes to GitHub:

| The last commit of the branch | What happens |
|---|---|
| belongs to this version | nothing |
| belongs to a version that customers had, or that this version was made from | a new commit on the branch |
| is anything else, such as a push that nobody published | a pull request. The branch stays as it is |

When GitHub refuses the commit, for example because the branch is protected, it becomes a pull request too. The platform never forces a push. When GitHub refuses the pull request as well, the page **Code on GitHub** shows what GitHub said, and **Read now** tries again.

A change of colours or fonts alone is not sent. When a version is sent, the colours and fonts saved for it go with it.

## Disconnect

Click **Disconnect** on the same page. The repository, the versions and the live shop stay as they are. A version that was not sent yet is not sent any more.
