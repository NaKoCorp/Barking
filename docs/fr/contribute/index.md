---
title: Contribuer
description: L'organisation du code de Barking, les crates Rust, le rôle et les dépendances de chacune, et la place de l'app iPhone.
---

Barking est un workspace Rust de neuf crates, plus une app iPhone en Swift qui utilise le même cœur par des bindings générés. Cette page décrit l'organisation du code, pour savoir où placer une modification avant d'ouvrir un fichier.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Si vous trouvez une faille, voir [Signaler une faille](../security/report.md) plutôt que d'ouvrir une issue.

## Architecture

<!-- figure: crates-map -->

Le code se partage selon une ligne : ce qui se passe sur votre appareil, et ce qui se passe sur le réseau.

- **Sur l'appareil**, `barking-core` fait toute la cryptographie et le stockage, sans aucun accès réseau. `barking-net` y ajoute la vue du réseau et la synchronisation. Le client en ligne de commande (`barking-cli`) et l'app iPhone (par `barking-ffi`) reposent sur les deux.
- **Sur le réseau**, `barking-node` stocke les paquets et répond aux clients ; `barking-dht` permet aux nœuds de se trouver ; `barking-push` transforme des jetons de réveil scellés en notifications Apple.
- **Entre les deux**, `barking-packet` définit le paquet que toutes les parties manipulent, et `barking-proto` la façon dont clients et nœuds se parlent.

## Les crates

| Crate | Rôle | Dépend de (dans le workspace) |
|---|---|---|
| [`barking-packet`](../../../crates/barking-packet) | Le paquet universel : un en-tête en clair de 40 octets, trois tailles (245 octets, 1 Kio, 16 Kio), les accusés de réception par secret révélé, la fragmentation pour les liaisons à petit MTU. | aucune |
| [`barking-core`](../../../crates/barking-core) | Le cœur de la messagerie, sans réseau ni code de plateforme : identités et phrase de récupération, cartes de contact, PQXDH, Double Ratchet, boîtes aux lettres, demandes de contact, appareils liés, journal de transparence, stockage SQLCipher. | `barking-packet` |
| [`barking-proto`](../../../crates/barking-proto) | Le protocole client-nœud : messages et trames, preuve de travail sur les dépôts, identité des nœuds, TLS 1.3 épinglé sur la clé du nœud, client QUIC, jetons de réveil scellés. | `barking-packet` |
| [`barking-dht`](../../../crates/barking-dht) | La table de hachage S/Kademlia entre nœuds : distance, clés des boîtes aux lettres, table de routage, recherches et liste d'amorçage intégrée. | `barking-packet`, `barking-proto` |
| [`barking-net`](../../../crates/barking-net) | La vue du réseau côté client : nœuds connus, choix des nœuds responsables d'une boîte aux lettres, scores de fiabilité, plan de dépôt, état de synchronisation enregistré, et la synchronisation elle-même. | `barking-core`, `barking-dht`, `barking-packet`, `barking-proto` |
| [`barking-cli`](../../../crates/barking-cli) | Le client en ligne de commande `barking`, avec deux transports : les fichiers `.pkt` et le réseau (`barking sync`). Aussi `barking census`, qui parcourt le réseau pour la carte publique. | `barking-core`, `barking-dht`, `barking-net`, `barking-proto` |
| [`barking-node`](../../../crates/barking-node) | Le nœud relais : stockage SQLite, règles de dépôt et de récupération, limites anti-abus, serveur QUIC, réplication entre nœuds, abonnements de réveil. | `barking-dht`, `barking-packet`, `barking-proto` |
| [`barking-push`](../../../crates/barking-push) | Le relais de push sans état : il ouvre les jetons de réveil scellés que lui transmettent les nœuds, en limite le débit par appareil et les confie à APNs. Il ne stocke rien. | `barking-proto` |
| [`barking-machine`](../../../crates/barking-machine) | Les formats signés d'une machine hébergée : ses rapports, son inventaire et son enrôlement, et leurs signatures. Des données seulement, ni réseau ni stockage. | aucune |
| [`barking-agent`](../../../crates/barking-agent) | Le programme d'une machine hébergée : il mesure la machine, vérifie son verrouillage et envoie un rapport signé chaque minute. Il n'écoute sur aucun port et n'obéit à rien. | `barking-machine` |
| [`barking-ffi`](../../../crates/barking-ffi) | Les bindings UniFFI du cœur et de la couche réseau pour les apps mobiles. Chaque fonction exportée est bloquante et ne laisse jamais une panique passer côté Swift. | `barking-core`, `barking-net`, `barking-proto` |

Toutes les crates partagent la version du workspace et la licence AGPL-3.0-only, et aucune n'est publiée sur crates.io.

Deux contraintes structurent les dépendances :

- **`barking-core` ne touche jamais au réseau.** Tout ce qui fait des entrées-sorties passe par `barking-net`, derrière des traits : le cœur se teste sans socket.
- **Les nœuds ne dépendent pas du cœur.** `barking-node` et `barking-push` ne connaissent que les paquets et le protocole : ils ne voient jamais une clé capable d'ouvrir un message.

## L'app iPhone

L'app se trouve dans [`apple/`](../../../apple). Son projet Xcode est généré par XcodeGen à partir de [`apple/project.yml`](../../../apple/project.yml) et n'est pas versionné.

- `Barking/` : l'app elle-même, en SwiftUI, un dossier par fonctionnalité sous `Barking/Features/`.
- `BarkingKit/` : un framework partagé par l'app et l'extension. Il enveloppe les bindings générés de `barking-ffi` et contient le code du trousseau et de la Secure Enclave.
- `NotificationService/` : l'extension de notifications. À la réception d'un push, elle synchronise, déchiffre et affiche le message.
- `BarkingTests/` et `BarkingUITests/` : tests unitaires et tests d'interface.

`scripts/build-xcframework.sh` compile `barking-ffi` pour iOS dans `target/apple/BarkingFFI.xcframework`, avec ses bindings Swift. Voir [Développer](develop.md#application-ios).

## Les autres dossiers

| Dossier | Contenu |
|---|---|
| [`scripts/`](../../../scripts) | Contrôles, hooks git, scripts de release et de vérification, et leurs tests dans `scripts/tests/`. |
| [`docker/`](../../../docker) | L'image de compilation reproductible et les Dockerfiles des images de relais. |
| [`deploy/`](../../../deploy) | Les fichiers Docker Compose pour faire tourner un nœud, ou un nœud et le relais de push. |
| [`docs/`](../../../docs) | Cette documentation (`docs/en`, `docs/fr`), les exemples de configuration et unités systemd de `docs/deploy/`, et la procédure de release du mainteneur. |

## Pour la suite

- [Développer](develop.md) : lancer les contrôles, installer les hooks, ouvrir une pull request.
- [Écrire la documentation](docs.md) : les conventions de ces pages.
- [CONTRIBUTING.md](../../../CONTRIBUTING.md) et le [Contributor License Agreement](../../../CLA.md).
