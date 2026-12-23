---
title: Vérifier une release
description: Vérifier qu'un binaire ou une image de conteneur Barking vient du code source public, le recompiler soi-même, et devenir reconstructeur indépendant.
---

Cette page explique comment vérifier qu'un binaire `barking-cli`, `barking-node`, `barking-push` (le relais de notifications iOS), `barking-gate` (le guichet d'admission) ou `barking-agent` (l'agent d'une [machine hébergée](../server/machine.md)) publié, ou une image de conteneur publiée, a bien été produit par le workflow de release du projet à partir du code source public, et comment le recompiler vous-même. Elle explique aussi comment devenir reconstructeur indépendant.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Vérifier une release prouve d'où vient un binaire, pas que le code est exempt de failles.

## Ce qui est vérifié

Chaque release `vX.Y.Z` publiée sur GitHub contient, pour chaque cible, cinq binaires, `barking-cli-<version>-<cible>`, `barking-node-<version>-<cible>`, `barking-push-<version>-<cible>`, `barking-gate-<version>-<cible>` et `barking-agent-<version>-<cible>` (même version pour les cinq), ainsi que `SHA256SUMS` et `barking-machine-install-<version>.sh`, le script d'installation d'une machine hébergée. Les cibles sont `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` et `aarch64-apple-darwin` (macOS, non notarisé).

<!-- figure: release-verify -->

La vérification compte trois étapes :

1. **Sommes de contrôle.** Chaque binaire a la somme SHA-256 indiquée dans `SHA256SUMS`, et aucun fichier n'est en trop ni ne manque. Le script d'installation n'est pas dans `SHA256SUMS` : il est reconstruit à partir du tag et de ces binaires, et doit être identique. Si le tag est absent de votre clone, le script de vérification le signale et cette comparaison n'est pas faite.
2. **Attestations de provenance.** GitHub certifie que chaque binaire, ainsi que le script d'installation, a été produit par le workflow `.github/workflows/release.yml` du dépôt, à partir du tag `refs/tags/v<version>`, sur un runner hébergé par GitHub (`--deny-self-hosted-runners`). Si le tag existe dans votre clone, l'attestation doit aussi nommer le commit vers lequel pointe votre tag : un tag déplacé est rejeté. Si le tag est absent de votre clone, le script le signale et le commit n'est pas comparé.
3. **Recompilation (facultative, avec `--rebuild`).** Le script recompile les binaires depuis le tag sur votre machine et les compare aux binaires publiés.

## Modèle de confiance

Il n'y a pas de signature de mainteneur : aucune clé gardée hors ligne ne signe une release. Une release est compilée, attestée et publiée par le seul workflow de release, dès que deux compilations indépendantes de chaque cible sont identiques.

**GitHub est donc la seule racine de confiance des étapes 1 et 2.** Les attestations sont des signatures Sigstore délivrées à l'exécution du workflow. Elles prouvent où un binaire a été compilé : ce dépôt, le workflow de release, ce tag et ce commit. Elles ne protègent pas contre une compromission de GitHub, de ses runners ou du workflow de release, et quiconque prend le contrôle d'un compte de mainteneur peut publier une release qui passe ces deux étapes.

**La recompilation indépendante sert de contre-vérification.** Les compilations sont reproductibles : n'importe qui peut recompiler une release depuis son tag et doit obtenir les mêmes octets. Un binaire qui ne vient pas du code source tagué ne peut pas passer l'étape 3, quoi que dise l'attestation (l'étape 3 couvre les cibles que votre machine sait recompiler, voir plus bas). C'est la seule vérification qui ne repose pas sur l'infrastructure de compilation et de signature de GitHub. Elle montre que le binaire correspond au code source ; elle ne dit rien du code source lui-même, qui est public et peut être relu.

En pratique :

- lancez `scripts/verify-release.sh <version> --rebuild` quand vous le pouvez ;
- sinon, cherchez dans le dépôt `barking-rebuilds` des recompilations publiées par des personnes de confiance (voir [Devenir reconstructeur](#devenir-reconstructeur)).

## Prérequis

- `git` et `gh` (la CLI GitHub, connectée avec `gh auth login`), en version 2.68.0 ou plus récente : c'est la première qui accepte `gh attestation verify --source-ref` (`--signer-workflow` et `--deny-self-hosted-runners` sont plus anciens) ;
- pour la recompilation : Docker pour les cibles Linux, Docker aussi sur un Mac Apple Silicon. Pour `aarch64-apple-darwin`, il faut en plus `rustup` et le Xcode indiqué dans `.xcode-version` (voir [Limites](#limites)).

Clonez le dépôt et placez-vous à sa racine :

```sh
git clone https://github.com/NaKoCorp/Barking.git
cd Barking
```

## Vérification rapide

```sh
scripts/verify-release.sh <version>
```

`<version>` s'écrit sans le préfixe `v`, par exemple `scripts/verify-release.sh 0.17.0`. Le script prend le dépôt GitHub dans `--repo <propriétaire/dépôt>`, sinon dans la variable `BARKING_REPO`, sinon dans l'URL du remote `origin` du clone. Il télécharge les fichiers de la release `v<version>` avec `gh`, puis enchaîne les étapes : <!-- x-release-please-version -->

1. **Sommes de contrôle des binaires et script d'installation.**
2. **Attestations.** `gh attestation verify` pour chaque binaire et pour le script d'installation, lié au workflow `release.yml`, au tag `v<version>` et à son commit.
3. **Recompilation.** Non demandée.

Il se termine par `Version <version> verified ✓` et le code de sortie 0. Au moindre problème, il affiche « FAILURE at step … » et sort avec le code 1 : dans ce cas, n'utilisez pas le binaire.

Récupérez d'abord les tags (`git fetch --tags`), pour que l'étape 1 puisse reconstruire le script d'installation et l'étape 2 comparer le commit attesté à votre tag. Sans le tag, le code de sortie reste 0, mais la dernière ligne n'a pas de `✓` et dit que le script d'installation n'a pas été comparé.

Pour vérifier une release plus ancienne, utilisez le script de son propre tag : `git checkout v<version>`, puis la même commande. Une release plus ancienne peut avoir moins de programmes, et un script plus récent la refuse alors avec « incomplete set ».

Pour vérifier des fichiers déjà téléchargés, passez `--from-dir <dossier>` au lieu de laisser le script appeler `gh release download`. Le dossier doit contenir `SHA256SUMS`, **tous** les binaires de la release et le script d'installation : s'il en manque un, la vérification échoue. Les attestations sont toujours demandées à GitHub : l'étape 2 n'est jamais sautée, et elle a besoin de `gh` et d'une connexion réseau.

## Vérification complète par recompilation

```sh
scripts/verify-release.sh <version> --rebuild
```

En plus des deux premières étapes, le script recompile depuis le tag `v<version>`, puis compare les binaires obtenus à ceux de la release. La recompilation utilise **l'environnement de compilation enregistré dans le tag** (`scripts/repro-build.sh`, `docker/repro.Dockerfile`, `.xcode-version`, `rust-toolchain.toml`, extraits du tag avec `git archive`), jamais celui de votre copie de travail. Si le tag ne contient pas ces fichiers, le script s'arrête et le dit : recompilez alors à la main. Il recompile toutes les cibles que votre machine sait compiler :

- Linux x86_64 : la cible `x86_64-unknown-linux-musl`, par Docker ;
- Linux arm64 : la cible `aarch64-unknown-linux-musl`, par Docker ;
- macOS arm64 : la cible `aarch64-unknown-linux-musl`, qui exige Docker (sans Docker, le script échoue sur un Mac arm64) ; et la cible `aarch64-apple-darwin`, en natif, seulement avec `rustup` et le Xcode et le SDK de `.xcode-version`. Sinon, le script annonce que cette cible n'est pas recompilée ici : pour elle, la confiance repose sur la double compilation de la CI, l'attestation et les recompilations indépendantes.

Chaque cible Linux est compilée nativement sur sa propre architecture, jamais en émulation. Les autres cibles ne sont pas comparées. Si votre machine ne sait compiler aucune cible, le script échoue : rien n'a été recompilé.

Le tag `v<version>` doit exister dans votre clone (`git fetch --tags`).

Pour comparer à des compilations déjà faites, utilisez `--rebuilt-dir <dossier>` (qui implique `--rebuild`). Le dossier doit contenir **toutes** les cibles que votre machine sait compiler, produites par `repro-build.sh` (même `--out`) : une cible compilable ici mais absente du dossier fait échouer le script.

```sh
scripts/repro-build.sh --target <cible> --ref v<version> --out <dossier>
scripts/verify-release.sh <version> --rebuilt-dir <dossier>
```

`repro-build.sh` écrit les binaires `barking-cli-<version>-<cible>`, `barking-node-<version>-<cible>`, `barking-push-<version>-<cible>`, `barking-gate-<version>-<cible>` et `barking-agent-<version>-<cible>` et `SHA256SUMS` dans `<dossier>` (`dist/` par défaut), et affiche la somme de contrôle.

Si vous ne compilez qu'une seule cible, comparez à la main : compilez avec `scripts/repro-build.sh --target <cible> --ref v<version> --out <dossier>`, puis comparez les sommes affichées (une par binaire, ou celles de `<dossier>/SHA256SUMS`) aux lignes correspondantes du `SHA256SUMS` de la release.

### Compiler la bonne référence

Le binaire embarque la date du commit (`SOURCE_DATE_EPOCH` vaut l'horodatage du commit compilé : seul cet horodatage change le binaire, pas l'identifiant du commit). Il faut donc compiler **exactement le commit du tag**. Un commit recréé ou amendé, même au contenu identique, a un autre horodatage et produit un autre binaire. Si vos sommes diffèrent, vérifiez d'abord que `git rev-parse v<version>^{commit}` donne le commit attendu.

### Limites

- **Linux.** La compilation tourne dans une image Docker épinglée par son digest, avec Rust 1.99.1 sur Alpine et un jeu complet de versions APK épinglées dans `docker/apk/build.txt`. Les anciens paquets Alpine peuvent disparaître des dépôts publics : pour des recompilations à long terme, gardez-en une archive immuable, ou gardez l'image de compilation (voir [RELEASING.md](../../RELEASING.md)). Docker est indispensable.
- **macOS.** La compilation est native, dans le dossier fixe `/private/tmp/barking-repro-darwin`. Si ce dossier existe déjà, le script refuse de démarrer : supprimez-le après une compilation interrompue. La cible de déploiement est fixée à macOS 11.0. **La reproductibilité n'est garantie qu'avec les mêmes versions de Xcode et du SDK macOS que la CI.** Elles sont épinglées dans `.xcode-version` (runner GitHub, version de Xcode, version du SDK) ; les workflows sélectionnent ce Xcode et vérifient le SDK. `repro-build.sh` refuse de compiler cette cible si `xcodebuild -version` ou `xcrun --show-sdk-version` diffèrent (« Xcode/SDK differs from the CI's ») : installez ce Xcode et sélectionnez-le avec `sudo xcode-select -s /Applications/Xcode_<version>.app`. `rustup` est aussi nécessaire : le `rustc` de Homebrew, même à la même version, n'est pas la chaîne officielle et ne reproduit pas le binaire. Le script affiche les versions de Xcode, du SDK, de clang et de rustc utilisées.

## Images de conteneur

Chaque release publie aussi deux images, pour `linux/amd64` et `linux/arm64` :

- `ghcr.io/nakocorp/barking-node`
- `ghcr.io/nakocorp/barking-push`

Elles portent les tags `X.Y.Z`, `X.Y` et `latest` ; une pré-release (`X.Y.Z-rc.N`) n'a que son tag exact. Une image ne contient que le binaire Linux statique de la release (`barking-push` contient en plus les certificats racines des autorités de certification), sur une base vide, et tourne sous l'utilisateur non privilégié `65532`. Le workflow de release construit les images à partir des fichiers mêmes qu'il joint à la release, et la construction vérifie chaque binaire contre `SHA256SUMS`.

Le workflow de release atteste chaque image, comme chaque binaire. Pour vérifier une image :

```sh
gh attestation verify oci://ghcr.io/nakocorp/barking-node:<version> -R NaKoCorp/Barking
```

Pour exiger en plus le workflow de release, le tag et un runner hébergé par GitHub, comme le fait `verify-release.sh` pour les binaires :

```sh
gh attestation verify oci://ghcr.io/nakocorp/barking-node:<version> -R NaKoCorp/Barking \
  --signer-workflow NaKoCorp/Barking/.github/workflows/release.yml \
  --source-ref refs/tags/v<version> --deny-self-hosted-runners
```

Un tag peut être déplacé plus tard vers une autre image ; un digest, non. Relevez le digest de l'image vérifiée, vérifiez-le et lancez l'image par son digest :

```sh
docker buildx imagetools inspect ghcr.io/nakocorp/barking-node:<version>
gh attestation verify oci://ghcr.io/nakocorp/barking-node@sha256:<digest> -R NaKoCorp/Barking
docker pull ghcr.io/nakocorp/barking-node@sha256:<digest>
```

Prenez le digest de l'index d'image, affiché sur la ligne `Digest:` : il couvre les deux architectures.

Le modèle de confiance est le même que pour les binaires : l'attestation repose sur GitHub seul. Pour une vérification qui n'en dépend pas, vérifiez la release avec `scripts/verify-release.sh <version> --rebuild`, puis construisez l'image vous-même à partir des fichiers vérifiés (`docker/node.Dockerfile`, `docker/push.Dockerfile` ; voir [Un relais avec Docker](../server/docker.md)).

## Devenir reconstructeur

Plusieurs recompilations identiques, faites par des personnes différentes, attestent publiquement que le binaire correspond au code. Ce sont elles qui font tenir le modèle de confiance pour qui ne peut pas recompiler, et pour les cibles qu'une machine donnée ne sait pas compiler. Pour y participer :

1. **Recompilez une cible depuis le tag**, comme ci-dessus, sur une machine que vous maîtrisez.
2. **Comparez la somme obtenue** à celle de `SHA256SUMS`, à la main ou avec `verify-release.sh --rebuilt-dir` si votre dossier contient toutes les cibles compilables sur votre machine.
3. **Publiez votre résultat** dans le dépôt `barking-rebuilds`, sous forme d'une entrée à ce format :

   ```yaml
   version: <version>
   target: <cible>
   sha256: <somme de contrôle du binaire que vous avez compilé>
   identical: yes|no
   date: <date de la recompilation, AAAA-MM-JJ>
   ```

   Ce format est fixe. Signez l'entrée avec une clé à vous (un commit signé suffit), et faites connaître votre clé publique pour que l'entrée puisse être vérifiée.

Publiez aussi vos résultats `identical: no` : ce sont eux qui donnent l'alerte. Le dépôt `barking-rebuilds` reste à créer ; ce format est celui que le projet a fixé.

## Règle de mise à jour

Les mises à jour automatiques n'existent pas encore. Quand elles existeront, un nœud ou une app n'installera une mise à jour que si :

- la release est authentique. La manière dont un programme de mise à jour l'établira sans signature de mainteneur sera décidée avec ce code ;
- la version est **strictement plus récente** que celle installée, ce qui empêche de forcer un retour à une version vulnérable.

## Android et iOS

- **Android.** L'APK sera reproductible quand l'app Android sortira. Son contenu sera comparé hors bloc de signature, comme le fait F-Droid.
- **iOS.** Une app installée depuis l'App Store **ne peut pas être vérifiée**. Apple chiffre chaque binaire puis le re-signe avec ses propres clés : la somme de contrôle de ce que vous installez ne peut pas être comparée à celle du code source. Ce que fait le projet à la place : documenter cette limite ici, et publier, pour les auditeurs, une version iOS compilée depuis le code public. Elle permettra d'auditer ce code, mais pas de prouver que la version de l'App Store en vient.

Aucune de ces deux apps n'est encore sortie. Aujourd'hui, les releases contiennent `barking-cli`, `barking-node`, `barking-push`, `barking-gate` et `barking-agent`.
