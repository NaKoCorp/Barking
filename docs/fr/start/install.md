---
title: Installer
description: Récupérer les binaires d'une release et les vérifier, les compiler avec cargo, lancer un relais avec Docker, ou compiler l'app iPhone.
---

Barking fournit trois programmes : `barking` (le client en ligne de commande), `barking-node` (le nœud relais) et `barking-push` (le relais de réveil des iPhone). Choisissez la voie qui vous convient : un binaire publié, une compilation depuis les sources, ou une image de conteneur pour un relais.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](limits.md).

## Binaires des releases

Chaque release de la [page des releases](https://github.com/NaKoCorp/Barking/releases) contient, pour chaque cible, `barking-cli-<version>-<cible>`, `barking-node-<version>-<cible>`, `barking-push-<version>-<cible>`, `barking-gate-<version>-<cible>` et `barking-agent-<version>-<cible>`, ainsi qu'un fichier `SHA256SUMS` et le script d'installation d'une [machine hébergée](../server/machine.md).

| Cible | Système |
|---|---|
| `x86_64-unknown-linux-musl` | Linux sur x86-64 (binaire statique) |
| `aarch64-unknown-linux-musl` | Linux sur ARM64, par exemple un Raspberry Pi sous système 64 bits (binaire statique) |
| `aarch64-apple-darwin` | macOS sur Apple silicon (non notarisé) |

1. **Téléchargez les binaires et `SHA256SUMS`.** Depuis la page des releases, ou avec la CLI GitHub :

   ```sh
   gh release download v<version> -R NaKoCorp/Barking
   ```

2. **Vérifiez-les avant de les lancer.** Depuis un clone du dépôt, `scripts/verify-release.sh` contrôle les sommes de contrôle et les attestations de provenance GitHub, et peut recompiler les binaires pour les comparer :

   ```sh
   scripts/verify-release.sh <version> --from-dir <dossier-de-téléchargement>
   ```

   Chaque étape, et ce qu'elle prouve, est détaillée dans [Vérifier une release](../security/verify.md).

3. **Installez le client.** Renommez le binaire et placez-le dans votre `PATH` :

   ```sh
   install -m 0755 barking-cli-<version>-<cible> ~/.local/bin/barking
   ```

Le client range ses données dans `~/.barking`. Utilisez `--home <dossier>` pour séparer plusieurs identités.

## Compiler avec cargo

Installez Rust avec [rustup](https://rustup.rs). La chaîne de compilation est épinglée dans [`rust-toolchain.toml`](../../../rust-toolchain.toml) : rustup installe cette version exacte à la première compilation.

```sh
git clone https://github.com/NaKoCorp/Barking.git
cd Barking
cargo build --release -p barking-cli -p barking-node -p barking-push
```

Les binaires se trouvent dans `target/release/` : `barking`, `barking-node` et `barking-push`.

> [!NOTE]
> Un `cargo build` local ne donne pas les mêmes octets qu'une release. Les binaires publiés sortent d'un environnement de compilation épinglé ; pour en reproduire un, utilisez `scripts/repro-build.sh` comme décrit dans [Vérifier une release](../security/verify.md#vérification-complète-par-recompilation).

## Images Docker pour un relais

Chaque release publie aussi `ghcr.io/nakocorp/barking-node` et `ghcr.io/nakocorp/barking-push`, pour `linux/amd64` et `linux/arm64`, avec les tags `X.Y.Z`, `X.Y` et `latest`. Une image ne contient que le binaire statique de la release, sur une base vide, et tourne sous un utilisateur non privilégié.

```sh
docker run --rm -v barking-node:/var/lib/barking-node ghcr.io/nakocorp/barking-node:<version> init
docker run -d --name barking-node -v barking-node:/var/lib/barking-node -p 4433:4433/udp ghcr.io/nakocorp/barking-node:<version>
```

Pour aller plus loin :

- [Un relais avec Docker](../server/docker.md) : volumes, configuration, mises à jour ;
- [Docker Compose sur un Mac](../server/compose.md) : un nœud, ou un nœud et le relais de push ;
- [systemd](../server/systemd.md) : le binaire en service, sans Docker ;
- [Vérifier une image](../security/verify.md#images-de-conteneur) : savoir d'où vient une image et la lancer par son digest.

## App iPhone

L'app fonctionne sur iPhone uniquement, à partir d'iOS 26.0. Elle n'est pas encore sortie sur l'App Store. En attendant, vous pouvez la compiler depuis les sources sur un Mac avec Xcode : les étapes sont dans [Développer : l'application iOS](../contribute/develop.md#application-ios).

Pour se servir de l'app une fois installée : [L'app iPhone](../app/index.md).

## Pour la suite

- [Concepts](concepts.md), si ce n'est pas déjà fait.
- [Votre première conversation](../cli/first-conversation.md) avec le client en ligne de commande.
- [Faire tourner un relais](../server/index.md).
