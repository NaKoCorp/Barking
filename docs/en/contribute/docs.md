---
title: Write the documentation
description: How the Barking documentation is organized and written, with its pages, links, figures, screenshots, callouts, steps, translation and CI checks.
---

This documentation lives in the Barking repository, next to the code, and changes in the same pull request as the code it describes. The website publishes the `docs/` folder of each release, so a page you merge goes online with the next release.

## Where pages live

```text
docs/
  toc.yml                  order of the sections and pages, shared by both languages
  en/<section>/<page>.md   English
  fr/<section>/<page>.md   French, same paths
  assets/screens/<lang>/   screenshots of the app, <name>-light.png and <name>-dark.png
  deploy/                  configuration examples and systemd units
```

Every page exists in both languages, at the same path. A section's landing page is `index.md`; the title of a section is the `title` of its `index.md`.

[`docs/toc.yml`](../../toc.yml) lists the sections in order, each with its pages, by name without `.md`:

```yaml
sections:
  - id: start
    pages: [index, concepts, install, limits]
```

The site follows this order for the sidebar and for the previous and next links. To add a page, add it to `toc.yml` and create it in `en/` and `fr/`.

## Frontmatter

Each page starts with a title and a one-sentence description:

```yaml
---
title: Run a relay with Docker
description: One sentence, shown under the title and in search results.
---
```

The title is short, in sentence case, with no final period. The description stays under 160 characters. Do not write a level-1 heading: the site makes one from the title. Sections start at `##`.

## Links

- **To another page**: a relative path to its `.md` file, with an optional heading anchor, such as `[the sync command](../cli/reference.md#barking-sync)`. The link works on GitHub, and the site rewrites it to the same page in the same version and language. A link to a page that does not exist fails the site build.
- **To a heading**: anchors are GitHub's: the heading in lowercase, spaces turned into dashes, punctuation removed.
- **To a file of the repository**: a relative path from the page, such as `[compose.yaml](../../../deploy/compose.yaml)`. The site turns it into a link to the file on GitHub.

## Figures

A figure is a line of its own, with a blank line before and after:

```text
<!-- figure: concepts-map -->
```

GitHub does not show it. The site replaces it with the drawing of that name, in the language of the page; an unknown name fails the site build, so a new figure needs its drawing on the website side first. Write the text around a figure so that the page reads fine without it.

## Screenshots

Screenshots of the app go in `docs/assets/screens/<lang>/` (`en` or `fr`, each showing the app in that language), in two versions: `<name>-light.png` and `<name>-dark.png`. Link the light one, with an alternative text that says what the screen shows:

```text
![Adding Sam: the name, the fingerprint, an alias field and the Send an invitation switch](../../assets/screens/en/add-contact-light.png)
```

GitHub shows the light version. The site shows the one that matches the reader's theme. Both files must exist.

## Callouts

Use GitHub's syntax: the type on a line of its own, then the text.

```text
> [!WARNING]
> Keep the recovery phrase offline.
```

The types are `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]` and `[!WARNING]`. Keep them for what the reader must not miss.

## Steps

A procedure is a numbered list where every item starts with a sentence in bold. Code blocks inside an item are indented to the item:

````text
1. **Create the identity.** The command asks for a passphrase.

   ```sh
   barking init --name laptop
   ```

2. **Print your contact card.**
````

The site renders such a list as a rail of numbered steps.

## Code blocks

- Every code block names its language: `sh`, `toml`, `yaml`, `json` or `text`.
- Shell commands have no `$ ` prompt, so that they copy cleanly. Show output in a separate `text` block.
- Placeholders are written `<like-this>`.

## Style

- Lead with what the reader came to do. Say what happens and why, then how.
- Short paragraphs, plain words. No hype ("seamless", "powerful", "simply", "just", "easy").
- No em dash, in either language: use a colon, a comma, parentheses or a new sentence.
- Facts come from the code. Read it before writing a number, a default, an option or a behaviour, and never invent users, figures or benchmarks.
- A page that touches security says that Barking is a prototype, not externally audited, and that relays can see client IP addresses.

## Translation

Write the French page in French, not as a word-for-word translation of the English one.

- Address the reader as « vous », and use « » for quotes.
- Keep the technical terms French developers use: relais, nœud, paquet, boîte aux lettres, empreinte, phrase de récupération, code de sécurité.
- Command names, options, file names and configuration keys stay as they are.
- When you name a button or a screen of the app, use its French label from [`apple/Barking/fr.lproj/Localizable.strings`](../../../apple/Barking/fr.lproj/Localizable.strings). As house style, French pages quote button labels in bold with a straight apostrophe (`'`), even where the app shows a curly one. Screen titles are quoted with « » instead.

Both pages change in the same pull request.

## What the CI checks

`scripts/check-docs.sh` runs in `scripts/check.sh` and in the CI. It checks that:

1. each page of `docs/en` has its twin in `docs/fr`, and the reverse;
2. each page of `toc.yml` exists in both languages, and each page is in `toc.yml`;
3. each relative link leads to a file that exists (links inside code blocks and inline code are ignored);
4. each page has a `title` and a `description`.

Run it before you commit. It prints one line per problem:

```sh
scripts/check-docs.sh
```

```text
missing fr/cli/sync.md
broken link in en/cli/index.md: ../cli/nope.md
```

Rust tests also keep the reference pages in step with the binaries:

- every `barking` command, including `node …` and `link …`, has a `### barking <command>` heading in `cli/reference.md`, and each of its long options appears under it;
- the same for `barking-node` in `server/reference.md`, and every key of [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml), commented or not, appears in backticks in `server/configuration.md`, under `## Top level` or under the `##` heading that names its `[table]`;
- the same for `barking-push`: its commands and options in `server/reference.md`, and the keys of [`docs/deploy/barking-push.toml.example`](../../deploy/barking-push.toml.example) in `server/push.md`;
- the tables of [`server/machine.md`](../server/machine.md) hold every field that a hosted machine sends in its report, its inventory and its enrolment, and no other.

Both languages are checked. These tests run with the others; to run only them:

```sh
cargo test -p barking-cli -p barking-node -p barking-push docs_tests
cargo test -p barking-agent the_page_lists
```

A new command, option or configuration key therefore needs its documentation in the same pull request.
