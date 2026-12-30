---
title: Développer
description: Préparer une copie de Barking, lancer les contrôles et les tests, installer les hooks git, compiler l'app iPhone et ouvrir une pull request.
---

Cette page vous mène d'un clone tout neuf à une pull request : les outils à installer, les contrôles à lancer, et les conventions que la CI fait respecter.

## Préparer

1. **Installez Rust avec rustup.** La chaîne de compilation est épinglée dans [`rust-toolchain.toml`](../../../rust-toolchain.toml), avec `rustfmt`, `clippy` et les cibles des releases : rustup l'installe la première fois que vous lancez `cargo` dans le dépôt.
2. **Installez cargo-nextest (conseillé).** `scripts/check.sh` s'en sert pour lancer les binaires de test en parallèle, et se rabat sur `cargo test` sans lui.
3. **Installez les outils de sécurité.** Les hooks git et `scripts/security-check.sh` en ont besoin ; sur macOS :

   ```sh
   brew install gitleaks trivy cargo-deny zizmor actionlint shellcheck
   ```

4. **Installez les hooks git.**

   ```sh
   scripts/install-hooks.sh
   ```

## Lancer les contrôles

```sh
scripts/check.sh
```

Dans l'ordre, il lance :

- les contrôles de la documentation : `scripts/check-docs.sh` sur `docs/` et ses propres tests (voir [Écrire la documentation](docs.md#ce-que-teste-la-ci)) ;
- `cargo fmt --check` ;
- `cargo clippy --all-targets --locked -- -D warnings` : un avertissement fait échouer le contrôle ;
- les tests : avec cargo-nextest, le profil `default`, puis les tests de documentation ; sans lui, `cargo test --workspace --locked` ;
- les tests des scripts de déploiement (`scripts/tests/stack-init.sh`, `scripts/tests/relay-replica.sh`), qui utilisent de fausses commandes `docker` et `ssh` et n'ont besoin d'aucun démon ;
- si `docker compose` est installé, `scripts/tests/compose-config.sh`, qui résout [`deploy/compose.yaml`](../../../deploy/compose.yaml) pour les deux profils.

Le profil nextest `default` sert au travail courant, parce qu'il est rapide : il laisse de côté les binaires de test qui démarrent de vrais nœuds en QUIC ou qui prennent plus de deux secondes. La CI les lance tous sur chaque pull request ; pour les lancer vous-même :

```sh
scripts/check.sh --full
```

`--full` utilise le profil `slow`, qui lance tous les binaires de test. Les tests réseau ouvrent des sockets UDP locales sur `127.0.0.1`. Les profils sont définis dans [`.config/nextest.toml`](../../../.config/nextest.toml).

Quand vous travaillez sur une seule crate, testez-la seule :

```sh
cargo nextest run -p barking-core
```

## Hooks git

`scripts/install-hooks.sh` crée dans le dossier des hooks de votre clone des liens vers les hooks versionnés de `.githooks/`. Il refuse de remplacer un hook existant qui n'est pas un lien symbolique, et ne touche pas aux autres hooks.

- **pre-commit** : `scripts/security-check.sh --staged` sur les changements indexés : aucun fichier d'identifiants, aucun secret.
- **pre-push** : `scripts/security-check.sh --push` sur les commits poussés : les deux mêmes contrôles.

Chacun prend une seconde. Les hooks ne gardent que ce qui ne se rattrape pas une fois les commits publics : un secret dans l'historique. Le formatage, clippy, les tests et les autres contrôles de sécurité tournent dans la CI, qui les exige avant un merge. Ne contournez pas les hooks avec `--no-verify` : un secret trouvé par la CI est déjà publié.

## Contrôles de sécurité

`scripts/security-check.sh` lance les contrôles d'un dépôt public. Les hooks et le job `security` de la CI appellent le même script.

| Mode | Quand | Ce qu'il couvre |
|---|---|---|
| `--staged` | pre-commit | les changements sur le point d'être commités, fichiers et gitleaks seulement |
| `--push <revs...>` | pre-push | ces commits, fichiers et gitleaks seulement |
| `--range <a>..<b>` | pull requests | ces commits |
| `--all` | à la main | tout l'historique et toute l'arborescence |

| Contrôle | Ce qu'il refuse | Modes |
|---|---|---|
| fichiers | les fichiers d'identifiants (clés APNs, certificats, profils de provisionnement, `.env`, clés SSH, `apple/Local.xcconfig`), même chiffrés (`*.age`, `*.sops.*`), quel que soit leur contenu ; dans chaque commit, sauf avec `--all`, qui regarde l'arborescence actuelle | tous |
| gitleaks | les secrets dans les commits ou dans le diff indexé, même chiffrés ([`.gitleaks.toml`](../../../.gitleaks.toml)) | tous |
| shellcheck | les avertissements dans les scripts shell modifiés | `--range`, `--all` |
| trivy | les dépendances vulnérables, secrets et erreurs de configuration classés HIGH ou CRITICAL ([`trivy.yaml`](../../../trivy.yaml)) | `--range`, `--all` |
| cargo-deny | les avis RustSec, les licences incompatibles avec l'AGPL, les sources autres que crates.io ([`deny.toml`](../../../deny.toml)) | `--range`, `--all` |
| zizmor, actionlint | les problèmes dans les workflows GitHub Actions | `--range`, `--all` |

Un outil manquant fait échouer le contrôle, avec la façon de l'installer.

## Application iOS

Il vous faut un Mac avec Xcode (la version de `.xcode-version` est celle qu'utilise la CI), rustup et [XcodeGen](https://github.com/yonaskolb/XcodeGen). L'app vise iOS 26.0, sur iPhone uniquement.

1. **Indiquez votre équipe Apple.** Copiez le modèle et renseignez `DEVELOPMENT_TEAM` :

   ```sh
   cp apple/Local.xcconfig.example apple/Local.xcconfig
   ```

   `apple/Local.xcconfig` est ignoré par git, et `scripts/security-check.sh` refuse de le commiter. Il peut aussi désigner un relais de push (`BARKING_RELAY_*`) et les nœuds avec lesquels démarre une nouvelle installation (`BARKING_BOOTSTRAP_NODES`) ; sans relais de push, les notifications restent désactivées.

2. **Compilez la bibliothèque Rust.** La commande compile `barking-ffi` pour l'iPhone et le simulateur, et génère les bindings Swift dans `target/apple/` :

   ```sh
   scripts/build-xcframework.sh
   ```

   Ajoutez `--release` pour la configuration Release : elle refuse une bibliothèque compilée avec le profil de développement. Pour le simulateur, la bibliothèque ne contient que l'architecture arm64 (Mac Apple silicon).

3. **Générez le projet Xcode.**

   ```sh
   cd apple && xcodegen generate
   ```

4. **Ouvrez `apple/Barking.xcodeproj` et lancez.** Choisissez le schéma `Barking` et votre iPhone.

Pour compiler et tester sans ouvrir Xcode, `scripts/test-ios.sh` régénère le projet et la bibliothèque quand ils sont périmés, puis compile une fois et lance chaque plan de test sans recompiler :

```sh
scripts/test-ios.sh build
scripts/test-ios.sh unit
scripts/test-ios.sh ui
scripts/test-ios.sh all
```

`unit` et `ui` acceptent des noms de classes de test pour ne lancer que celles-là. `tour en`, `tour fr` et `tour ax3` lancent la visite à captures d'écran en anglais, en français, ou avec une grande taille de texte d'accessibilité. Le script crée un simulateur nommé `Barking iPhone` s'il n'en existe aucun. `scripts/test-ios.sh --help` liste toutes les options.

## Pull requests

Les commits d'une pull request sont regroupés en un seul à la fusion (squash) : le titre devient le message du commit, et release-please s'en sert pour choisir la prochaine version et rédiger le changelog. Les titres suivent donc les [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) :

```text
<type>(<scope>)!: <description>
```

- `type` vaut `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `ci`, `build`, `chore` ou `revert`.
- La portée (`scope`) et le `!` (changement incompatible) sont facultatifs. Une portée s'écrit en minuscules, chiffres, `.`, `_`, `/` et `-`.
- Une seule ligne, sans espace final.

Exemples : `feat: …`, `fix(node): …`. Le contrôle `PR title` lance `scripts/check-pr-title.sh` sur chaque pull request.

## Contributor License Agreement

Avant que votre première pull request puisse être fusionnée, vous signez le [Contributor License Agreement](../../../CLA.md), une fois pour toutes. Quand le bot le demande, publiez ce commentaire sur la pull request :

```text
I have read the CLA Document and I hereby sign the CLA
```

Vous gardez le droit d'auteur sur ce que vous apportez, et vous autorisez le mainteneur à le distribuer aussi sous d'autres licences, commerciales comprises. En retour, tout ce qui est fusionné reste disponible sous AGPL-3.0 ou sous une autre licence approuvée par l'OSI. Les signatures sont publiques : elles sont enregistrées sur la branche `cla-signatures`. [CONTRIBUTING.md](../../../CONTRIBUTING.md) en donne le résumé, CLA.md le texte complet (en anglais).

## Pour la suite

- [Contribuer](index.md) : la carte des crates.
- [Écrire la documentation](docs.md), si votre changement touche ce que voit un utilisateur.
