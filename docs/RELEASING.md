# Publishing a release

Maintainer procedure. Releases are automatic: merging pull requests keeps a release pull request up to date, and merging that one publishes the binaries and the container images. Nothing is built or signed on the maintainer's machine.

```
pull request (Conventional Commits title) ──squash──▶ main
                                                       │  release-please.yml
                                                       ▼
                               release pull request (version, Cargo.lock, CHANGELOG.md)
                                                       │  merged by the maintainer
                                                       ▼
                                  tag vX.Y.Z and draft release (release notes)
                                                       │  release.yml
                                                       ▼
        tag check ─▶ double build ─▶ comparison ─▶ attestations, files attached, release published
                                                       │
                                                       ▼
                                  images pushed to ghcr.io and attested
```

## Prerequisites

- The right to merge into `main`.
- `gh` 2.68.0 or newer, logged in (`gh auth login`), to follow the workflows and to run the final check.
- For the final check with a rebuild: Docker, and for the macOS target an Apple Silicon Mac with `rustup` and exactly the Xcode and SDK given in `.xcode-version` (otherwise that target is skipped, see [the verification guide](en/security/verify.md)).

There is no signing key and no secret to keep on a maintainer machine.

## GitHub settings to configure once

The workflows rely on these settings. The first six must be in place before the first release; the last two come after it.

1. **Allowed actions.** In the repository's Actions settings, allow these third-party actions next to the GitHub-owned ones: `googleapis/release-please-action@*`, `docker/login-action@*`, `docker/setup-buildx-action@*`, `docker/metadata-action@*`, `docker/build-push-action@*`. Without them, the workflows fail to load. Every action stays pinned by commit SHA in the workflow files.
2. **Release GitHub App.** Create a GitHub App with the repository permissions Contents and Pull requests in read and write, and install it on `NaKoCorp/Barking` only. Create the `release-please` environment, restricted to the `main` branch, with the variable `RELEASE_APP_CLIENT_ID` and the secret `RELEASE_APP_PRIVATE_KEY`. `release-please.yml` uses the App's token instead of `GITHUB_TOKEN`: a pull request or a tag created with `GITHUB_TOKEN` starts no workflow, so the release pull request would get no checks and the tag would not start `release.yml`.
3. **`release tags` ruleset.** It restricts who can create `v*` tags and forbids moving or deleting them. Add the App to its bypass list, so that release-please can create the tag.
4. **`release` environment.** Only `v*` tags may deploy to it. The job of `release.yml` that attests and publishes runs in this environment.
5. **Squash commits.** The squash commit must take the pull request's title and description:

        gh api -X PATCH repos/NaKoCorp/Barking -f squash_merge_commit_title=PR_TITLE -f squash_merge_commit_message=PR_BODY

6. **`main` ruleset.** Squash merges only, up-to-date branches, and these required checks: `Rust checks (fmt, clippy, tests)`, `double build (PR)`, `release scripts` and `PR title`.
7. **Container packages.** After the first release, make the two packages `barking-node` and `barking-push` public on ghcr.io.
8. **Immutable releases** (recommended). Nothing is added to a release after its publication:

        gh api -X PUT repos/NaKoCorp/Barking/immutable-releases

The independent rebuilds are collected in the `barking-rebuilds` repository (entry format in [the verification guide](en/security/verify.md)), which is yet to be created.

## How a release happens

### 1. Pull requests carry a Conventional Commits title

Pull requests are squash-merged: the title becomes the commit message, the only thing release-please reads. The `PR title` check (`pr-title.yml`, `scripts/check-pr-title.sh`) refuses any other format:

    <type>(<scope>)!: <description>

- The scope and the `!` are optional. The scope is made of lowercase letters, digits, `.`, `_`, `/` and `-`.
- Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `ci`, `build`, `chore`, `revert`.
- `fix` and `perf` raise the patch version, `feat` raises the minor version. A breaking change (`!` after the type, or a `BREAKING CHANGE:` footer) raises the minor version while the version is 0.x.
- The changelog lists `feat` (Features), `fix` (Bug Fixes), `perf` (Performance) and `revert` (Reverts). The `refactor`, `docs`, `test`, `ci`, `build` and `chore` types are hidden from it and do not cause a release on their own.

### 2. The release pull request follows `main`

On every push to `main`, `release-please.yml` opens or updates a pull request titled `chore(main): release X.Y.Z`. It contains:

- the version in `Cargo.toml` (`[workspace.package]`, the single source that every crate inherits);
- the version of each workspace crate in `Cargo.lock`;
- the new section of `CHANGELOG.md`.

Each merge into `main` makes this pull request out of date. Release-please regenerates it on that same push, and its checks run again.

Read the changelog before merging; you can edit `CHANGELOG.md` on the release branch. Do it last: a later merge into `main` regenerates the pull request. The notes of the GitHub release may come from the pull request description rather than from `CHANGELOG.md`: check them on the published release, and edit them there if needed (`gh release edit <tag> --notes-file`). For the first release in particular, the commits that predate this procedure have no Conventional Commits title and are missing from the changelog: complete the section by hand.

### 3. Merge the release pull request

Merge it when you want to release. Release-please then creates the tag `vX.Y.Z` and a **draft** release that holds the release notes. The tag starts `release.yml`.

Before merging, you can run `ci` by hand on `main` to get the full double build of the three targets (`gh workflow run ci.yml --ref main`). Pull requests only run the `x86_64-unknown-linux-musl` double build, and only when they change the build environment. A tag does not move: a build that fails at release time costs a new version.

### 4. `release.yml` builds and publishes

1. **`tag and version`**: the tag's commit is an ancestor of `main`, and the tag is `v` followed by the workspace version.
2. **`double build`** (`repro-build.yml`): each target is built twice, on two fresh runners. `scripts/repro-build.sh` builds `barking-cli`, `barking-node`, `barking-push`, `barking-gate` and `barking-agent` separately, and refuses the build if the dependency tree of the node, of the push relay or of the agent contains OpenSSL or SQLCipher. `scripts/compare-copies.sh` then compares the two copies byte by byte and merges `SHA256SUMS`. The published programs are listed once, in `PROGRAMMES_PUBLIES` of `scripts/release-lib.sh`; `ci-scripts.sh` checks that `repro-build.sh` and `release.yml` ship exactly those. A new program goes in all three, or the release fails at publication. Any difference stops the release.
3. **`attestation and publication`**: checks the file names and the checksums, builds the install script of a hosted machine from `deploy/machine/` and these binaries (`scripts/build-installer.sh`), produces the provenance attestation of each binary and of that script, attaches the fifteen binaries (five programs, three targets), `SHA256SUMS` and `barking-machine-install-<version>.sh` to the draft, then publishes it. A release is therefore never visible without its files.
4. **`image node`** and **`image push`**: once the release is published, builds the images from those same files for `linux/amd64` and `linux/arm64`, pushes them to `ghcr.io/nakocorp/barking-node` and `ghcr.io/nakocorp/barking-push`, and attests each image digest. The attestation is stored in the registry next to the image.

Image tags: `X.Y.Z`, `X.Y` and `latest`. A pre-release (`X.Y.Z-rc.N`) only gets its exact tag and moves neither `X.Y` nor `latest`.

### 5. Final check

As any user would (it is the same command as in [the verification guide](en/security/verify.md)), from an up-to-date clone that contains the tag:

    git fetch --tags
    scripts/verify-release.sh <version> --rebuild

`<version>` is written without the `v` prefix, for example `0.2.0`. It must end with `Version <version> verified ✓`. This local rebuild is the only check made outside GitHub: do it for every release.

## Choosing the version

Release-please computes the next version from the titles merged since the last release. To force another one, such as `1.0.0` or a pre-release, end the description of a pull request with a `Release-As:` footer:

    Release-As: 1.0.0

The description becomes the body of the squash commit (setting 5 above), where release-please reads the footer. The release pull request then proposes that version.

## Rehearsing with a pre-release

Before the first release, and after any change to the release workflows, rehearse on a pre-release:

1. Open a pull request with an empty commit, titled `chore: release rehearsal`, whose description ends with `Release-As: 0.2.0-rc.1`. Merge it.
2. Merge the release pull request that follows.
3. Check the result:
   - the tag `v0.2.0-rc.1` exists, and the release is published with fifteen binaries, `SHA256SUMS` and `barking-machine-install-0.2.0-rc.1.sh`;
   - (the packages are private until you make them public, setting above: run `docker login ghcr.io` first)
   - `docker buildx imagetools inspect ghcr.io/nakocorp/barking-node:0.2.0-rc.1` lists `linux/amd64` and `linux/arm64`;
   - the image tags `latest` and `0.2` do **not** exist;
   - `docker run --rm ghcr.io/nakocorp/barking-push:0.2.0-rc.1 --version` prints the version;
   - `scripts/verify-release.sh 0.2.0-rc.1 --rebuild` ends with `verified ✓`;
   - rerunning `release.yml` (`gh run rerun <run-id>`) succeeds.

Check the version that the next release pull request proposes, and set it with `Release-As:` if it is not the one you want.

## Notification filtering

The NotificationService extension carries the `com.apple.developer.usernotifications.filtering` entitlement: it lets the extension drop a wake-up that has nothing to show (a removed reaction, content set aside, a copy of my own message). Apple grants it per team, on request. Until it is granted to the team, no signed TestFlight or App Store build can be produced (the provisioning profile would not carry it). Merging before is fine. The code does not branch on the entitlement.

## iOS archive

`scripts/ios-archive.sh` builds the Rust library, archives the Release configuration and exports it:

- `adhoc`: for the devices of the team's Ad Hoc profile. It gets production APNs tokens, as TestFlight does, so the public push relays wake it. `--install <UDID>` puts it on a connected iPhone (`xcrun devicectl list devices` gives the UDID).
- `appstore`: for App Store Connect (TestFlight).

The script reads the team from `apple/Local.xcconfig`. It fails if the app is not signed for the production APNs environment, or if `NotificationService` lacks the filtering entitlement. An `appstore` export also fails without a Klipy key (below); an `adhoc` one only warns.

### Klipy key

GIFs, stickers, clips and memes come from Klipy, called by the phone with the app's key (`BARKING_KLIPY_KEY` in `apple/Local.xcconfig`, never committed; it reaches the app as `BarkingKlipyKey`). An app built without it ships with media unavailable. Klipy limits a key in Testing mode to 100 requests an hour: App Store builds need a key with Production access, requested in Klipy's Partner Panel. The iOS release builds are made on the maintainer's Mac with that file, not in CI, so the key lives there and in no CI secret. Before an App Store build, check the key against the live API:

    BARKING_KLIPY_KEY=... cargo test -p barking-net klipy_live_smoke -- --ignored --nocapture

It searches, lists trending, loads a second page, a preview, a resolution and a media for each kind, and never prints the key.

Run it from `apple/`:

    cd apple && ../scripts/ios-archive.sh adhoc --install <UDID>

The App Store Compliance guard checks every archive and export before it runs, and it scans the directory a leading `cd` names. From the repository root it also scans the server crates. Their test strings (`127.0.0.1` in `#[cfg(test)]` modules) then count as a release backend, a critical finding that blocks the archive. From `apple/` it scans the app alone.

A development build gets sandbox APNs tokens. The public push relays serve production only, so they count such a token as `invalid` and never wake that phone. Test notifications with the Ad Hoc export.

## The relay list

A client that no relay answers tries the relays of a list signed with the relay list key. The key is offline and signs by hand. The code is `crates/barking-proto/src/relay_list.rs` (table `SIGNERS`) and `barking relay-list`. The list is a fallback: the built-in `crates/barking-dht/bootstrap.toml` stays the first way in. Neither one protects against censorship or an outage.

Until `SIGNERS` holds a signer, this version trusts nobody: no client and no relay asks for a list. `relay-list.yml` then ends green with a notice.

### Create the key (once)

On an offline machine:

    barking keys new relay-list --out relay-list.key

The file is new (the command refuses an existing one) and private (mode 0600). The command prints `keyid=` and `public=`: only the `public=` line leaves the machine. Copy `relay-list.key` onto two offline media, kept in two places. `barking keys public relay-list.key` prints the public lines again. Nothing else holds the key: not CI, not a password manager.

### Sign the first list

Write `relays.txt`, one `id@ip:port` per line (`#` starts a comment, 1 to 32 relays). Put in it only relays whose operator agreed. Then:

    barking relay-list sign --key relay-list.key --relays relays.txt --seq 1 --out list.json

`sign` asks each relay to prove its identity first. If one is silent, it names the line, writes nothing and fails (`--skip-check` signs anyway; do not use it for a published list). It writes a new file, valid 90 days (`--days`, 1 to 90). Check it with the public key:

    barking relay-list verify list.json --key <public hex>

It prints `signer=`, `seq=`, `expires_at=` and `relays=`.

### Publish it

The list lives at `https://www.nakocorp.com/relays/list.json`, in the site's repository (`NaKoCorp/Website`, file `relays/list.json`). Open a pull request there that adds `list.json`, and merge it. Then check the live file:

    barking relay-list verify https://www.nakocorp.com/relays/list.json --key <public hex>

Exit code 0 means the list is online and valid.

### Fill `SIGNERS`

In a pull request here, add to `SIGNERS` in `crates/barking-proto/src/relay_list.rs` one signer: name `NakoCorp`, the 32 bytes of the public key, and the URL (`https://www.nakocorp.com/relays/list.json`). Up to 3 URLs per signer. `the_signer_table_is_sound` checks the table (keys that parse and differ, 1 to 3 `https` URLs each, none repeated). Never put a test key there.

In the same pull request:

- Remove the notes that say this version trusts no signer yet, in English and French. Find them with:

        grep -rniE "trusts no signer|signer yet|still empty|aucun signataire|encore vide|does not yet|none yet" docs README.md

  They are in `docs/{en,fr}/app/{network,recover}.md`, `security/index.md`, `start/limits.md`, `server/{configuration,network,machine}.md`, `cli/{reference,messages,nodes}.md`, `docs/deploy/barking-node.toml` and `README.md`. Reread each hit: some lines only mention a limit and stay.
- Update the published privacy policy and the App Store privacy answers. From that version on, GitHub, which hosts the site, sees the IP address of a client that no relay answered. Do not release before both are updated.
- Add that site to "Who sees what" in the app (`apple/Barking/Features/Settings/DataMap.swift`), and to its description in `docs/{en,fr}/app/settings.md`.

### Update the relays first

A relay serves the list only if it runs a version that knows the signer. Update the relays before releasing the app, so that they serve the list from the first day. A relay that runs protocol 9 is never asked for a list.

Their config needs no change: leave the `[relay_lists]` section out. Without `urls`, a relay downloads from the URLs built in for every signer. An explicit `urls` replaces them, and a relay that has one would miss the list of a signer added later. If a config must have the section, for a copy you host for example, install the new binary first: an old one refuses a section it does not know and does not start.

### Every month

Sign a new list with `--seq` one above the last one, and publish it as above. A client refuses a number below the last it accepted for that signer, so the number only goes up. Each list is valid 90 days: signing every month leaves room for two missed months.

    barking relay-list sign --key relay-list.key --relays relays.txt --seq <last + 1> --out list-<seq>.json

Check the relays of `relays.txt` first: remove those that left, add those whose operator agreed.

### The weekly watch

`.github/workflows/relay-list.yml` runs every Monday (and by hand, `workflow_dispatch`). It builds the CLI and runs `barking relay-list verify --pinned --expires-within 30`: every URL of `SIGNERS` is fetched and checked against its signer's key, and must stay valid 30 more days. The URLs come from the table, not from the workflow. A red run means the list is missing, refused or close to its end: sign a new one.

### Before each release

Copy the relays of the current signed list into `crates/barking-dht/bootstrap.toml` (keep the ones already there that stay up). The built-in list stays the first way in; the signed list is the second.

### Lost or leaked key

A version that is out keeps its signers for ever: nothing removes a key from it. So the fix is a new version with a new key in `SIGNERS`, and a new list signed with it.

- **Lost key.** The published list stays valid until its date. Nobody can sign the next one, and a client of an old version that no relay answers gets nothing from the web once it expires (the relays also stop serving an expired list). Those clients still have the built-in relays and the ones they know. Sign with a new key, publish, release.
- **Leaked key.** Whoever holds the key can sign a list that every version with that key accepts, for up to 90 days, and with a high number that makes the real lists refused. Take `list.json` off the site, release a version without that key as fast as you can, and tell people to update. Clients on old versions can be led to relays chosen by someone else, until they update. A relay does not protect them: it checks the same key.
- **A new key.** Same steps as for the first one, with `--seq 1`: the number is kept per signer, so a new key starts again. Old versions refuse its lists as coming from an unknown key.

### Add a signer

A second signer removes the single point. The conditions:

- it runs a relay on a hosting provider that is not yet represented among the signers;
- it has a public contact;
- it re-signs its list before it expires.

Add its name, key and URLs (1 to 3, `https`) to `SIGNERS`, in a pull request; it only takes effect in the next version. With two valid lists or more, a client lets one signer count for 2 of the 3 answers it needs.

## Protocol 4

The client lifetime of a packet goes from 24 hours to 7 days (`DEFAULT_TTL_SECS`, issue #21). Only a node that speaks protocol 4 accepts such an expiry: the client deposits a 7-day packet on protocol 4 responsibles only, passing over protocol 3 ones, so such a packet lives only on protocol 4 nodes.

Until every node a build can reach speaks protocol 4, that packet reaches its recipient only through the fetch-side rule: in a full sync, a complete answer from a protocol 3 node does not settle a mailbox, and the client also reads the next responsibles until a protocol 4 one answers (or none is left). Wake subscriptions pass over the protocol 3 responsibles that the same sync met; a node not met yet counts as newer, so a subscription may still sit on a protocol 3 node until a later sync meets it. A quick sync does not read past a protocol 3 node: on a mixed network a 7-day packet may wait for the next full sync. On a network where many responsibles still speak protocol 3, each full sync reads more nodes per mailbox.

- Production nodes must run protocol 4 before any App Store build that carries the 7-day lifetime.
- Deploy order: the test node, then the TestFlight build, then the production nodes, then the App Store build.
- The client constant `DEFAULT_TTL_SECS` is the only revert switch: set it back and rebuild. Protocol 4 nodes still accept short packets. What protocol 4 accepts is fixed apart from it (`P4_MAX_EXPIRY_SECS` in `barking-proto`): a rebuilt node keeps accepting 7-day packets, and a client keeps sending its already sealed 7-day packets to protocol 4 nodes only.
- During the trial, the review contact and the development builds must run the new build: an older client refuses a message more than 2 days old.

## Preserving the Alpine environment

Linux builds use the pinned Rust/Alpine image and the APK versions in `docker/apk/build.txt`. Before a release, keep the signed APKs and the matching indexes in an immutable mirror, or keep the build image by its digest: the public Alpine repositories may remove old revisions. To change the image (digest) or a package, regenerate the full list (sorted `package=version` lines, the format that `docker/apk/install.sh` compares) and check that it is the same on x86-64 and ARM64, then get `ci` to pass (the pull request runs the double build): `docker/apk/install.sh` rejects any difference. `docker/apk/release.txt` plays the same role for the test image of the release scripts, and `docker/apk/push.txt` for the CA bundle of the `barking-push` image. Fuzzing keeps its Debian (glibc) image: AddressSanitizer does not support musl targets.

## Changing the CI's Xcode

`.xcode-version` fixes the macOS runner (`runner=`), the Xcode version (`xcode=`) and the SDK version (`sdk=`). The workflows select that Xcode, and the double build fails if the runner or the SDK differs. When GitHub removes that Xcode or runner from its images, choose a version listed in the image's README (`actions/runner-images` repository, `images/macos/macos-<n>-arm64-Readme.md`, sections "Xcode" and "Installed SDKs"). Update `.xcode-version`, the `runner` of the macOS rows of the matrix in `repro-build.yml` and the `runs-on` of the macOS jobs in `ci.yml`, then run `ci` by hand (`workflow_dispatch`). Each tag records its `.xcode-version`: an old version is rebuilt with the Xcode of its tag.

## When something fails

A difference between two builds means a non-reproducible build, a new source of non-determinism, or a compromise. Do not work around it.

- **`tag and version` fails.** The tag is not on `main`, or it does not match the workspace version. Nothing is built.
- **The comparison of the copies differs.** Nothing is attested or published; the tag and the draft stay. Open an issue with the workflow log. Look first for benign causes: a macOS runner image updated by GitHub with a different clang for the same Xcode, or an interrupted macOS build that left `/private/tmp/barking-repro-darwin` behind (delete it and rerun; this has no effect on the checksums).
- **A later job fails** (network, registry, GitHub API). Rerun the workflow: `gh run rerun <run-id>`. The publication job replaces the files of a draft and leaves an already published release untouched; the image jobs then run again. The build artifacts are kept for 7 days: after that, rerun all the jobs, not only the failed ones.
- **`no draft release for vX.Y.Z`.** The tag was pushed by hand. Releases are cut by merging the release pull request, never by pushing a tag.
- **Several releases exist for the tag.** Keep the one created by release-please, delete the others, then rerun the workflow.
- **The final check reports that the local rebuild differs.** To get the two checksums to compare:

        gh release download v<version> -R NaKoCorp/Barking --dir <d1>
        scripts/repro-build.sh --target <target> --ref v<version> --out <d2>

  then compare the lines of `<d1>/SHA256SUMS` and `<d2>/SHA256SUMS`. Check first that you built the right commit (`git rev-parse v<version>^{commit}`) and, for macOS, with the SDK of `.xcode-version` (`repro-build.sh` normally refuses another one). Open an issue with the two checksums, the tag's commit, the machine and the Docker version, or the Xcode version for macOS.

**Never move a tag.** The binary contains the commit date, so a recreated or amended commit gives different checksums. Fix the cause on `main` and release a new version. The draft of the failed version can be deleted (`gh release delete v<version> -R NaKoCorp/Barking`); its tag stays.

**Withdrawing a published release.** If a binary is disputed, delete the release (`gh release delete v<version> -R NaKoCorp/Barking`), delete the matching image versions on the two package pages of ghcr.io, and announce it. The image tags `X.Y` and `latest` that pointed to those versions go with them. Then publish a fixed version.

## Script tests

    scripts/tests/repro-twice.sh        # two builds from two paths, same checksums (Docker)
    scripts/tests/release-scripts.sh    # verify-release.sh against valid and tampered releases, install script included (Docker, offline)
    bash scripts/tests/ci-scripts.sh    # pull request titles, CI gate, comparison of the copies, published programs (no Docker)
    scripts/tests/images.sh <dir> <version>   # the two images build and start from a release directory

In `ci.yml`, the `release scripts` job runs `release-scripts.sh`, `ci-scripts.sh`, `stack-init.sh`, `relay-replica.sh` and `compose-config.sh`, and `scripts/check.sh` runs the format, clippy and Rust tests, on every pull request. `repro-twice.sh` and `images.sh` run on pull requests that change the build environment (lockfile, manifests, `build.rs`, toolchain, `docker/`, `.xcode-version`, build scripts, workflows); the `double build (PR)` job still reports, with its build skipped, on the others. Run by hand (`workflow_dispatch`), `ci` does the full double build of all targets with comparison of the copies, as `release.yml` does on every tag.

A push to `main` does not repeat what its pull request validated. The `gate` job (`scripts/ci-gate.sh`) skips the checks when the merged tree is exactly the tree the pull request tested and that run was green. In any other case, and in any doubt, the full CI runs.
