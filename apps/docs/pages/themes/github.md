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

Your repository is not in the list? Click **Choose repositories on GitHub** and add it there. If GitHub does not bring you back, open **Code on GitHub** and click **Continue to GitHub** again.

What happens next depends on the repository. Nothing changes for customers.

| The repository | What the platform does |
|---|---|
| is empty | It puts the present theme of the shop there. Choose the default branch, no other exists yet |
| has a branch without a theme, for example only a `README.md` | It adds the present theme of the shop to that branch |
| has a branch with files in `src/`, `public/` or `checks/`, or with `theme.tokens.json` | It reads the branch as a theme and makes a new version. A branch of another project is refused: choose another one |

If the rules of the branch forbid the platform to write to it, the page **Code on GitHub** says so. Allow it on GitHub and click **Read now**.

## 2. Make a change

Wait until the page **Code on GitHub** says **Connected**. The theme is then in your branch. Put the name of the branch in place of `YOUR_BRANCH`:

```bash
git clone --branch YOUR_BRANCH git@github.com:YOUR_NAME/YOUR_REPOSITORY.git theme
cd theme
# change src/components/Footer.astro
git commit -am "Footer: where we make things"
git push
```

Only a push to the connected branch becomes a version. For a new file run `git add` before the commit.

## 3. Watch it

The commit on GitHub gets a status with a link:

| Status | Means |
|---|---|
| pending | The version is being built and [checked](/themes/checks/), or waits until other versions are. |
| failure | The version did not pass, or the files are not a theme. The text says why. |
| success | The version passed. The link opens its checks in the admin. Close them, click **Preview**, then **Publish**. When it is not at the top of the page, find it in **Version history** |

## What is read

- `src/`, `public/`, `checks/`, `theme.tokens.json`, `package.json`, `astro.config.mjs` and `tsconfig.json`. The last three [belong to the platform](/themes/files/#files-of-the-platform).
- Anything else, such as `README.md` or `.github/`, is left alone. It still counts for the packed size and the number of files and folders, which are [limited as in an archive](/themes/files/#send-an-archive), and for the cap on everything unpacked together. The {{themes.unpacked}} for unpacked files count only the files of the theme.
- The platform reads what the branch holds at that moment. When you push several times quickly, it can leave out the commits in between.

## When a version is published in the admin

A version can also come from the code editor, or somebody goes back to an earlier one. After it is published, it goes to GitHub:

| The last commit of the branch | What happens |
|---|---|
| belongs to this version | nothing |
| belongs to a version that customers had, or that this version was made from | a new commit on the branch |
| is anything else, such as a push that nobody published | a pull request. The branch stays as it is |

When GitHub refuses the commit, for example because the branch is protected, it becomes a pull request too. The platform never forces a push. When GitHub refuses the pull request as well, the page **Code on GitHub** shows what GitHub said, and **Read now** tries again.

Colours and fonts that the shop changes in the admin without code are not sent by themselves. They go along when their version is sent. A version with a changed `theme.tokens.json` is sent like any other.

## Disconnect

Click **Disconnect** on the same page. The repository, the versions and the live shop stay as they are. A version that was not sent yet is not sent any more, but one that is just on its way can still arrive.
