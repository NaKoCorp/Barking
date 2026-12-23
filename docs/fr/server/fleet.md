---
title: Flotte NakoCorp
description: Comment NakoCorp fait tourner ses propres nœuds, relais de push et guichets d'admission depuis un seul inventaire avec scripts/fleet.sh.
---

Cette page s'adresse aux mainteneurs de NakoCorp. Elle décrit `scripts/fleet.sh`, l'outil qui fait tourner les serveurs de NakoCorp : autant de nœuds, de relais de push et de guichets d'admission que l'inventaire en liste, sans limite sur le nombre de copies. Vous n'en avez pas besoin pour faire tourner votre propre nœud : voir [Docker Compose](compose.md).

Chaque relais est une copie d'une même identité de relais derrière `push.barking.nakocorp.com`, et chaque guichet une copie d'une même identité de guichet derrière `gate.barking.nakocorp.com`. Chaque copie garde son propre quota. Les guichets calculent les mêmes clés de jour à partir d'un secret partagé (voir [Admission](admission.md)) : aucun guichet n'est principal, et aucune copie ne dépend de la machine du mainteneur.

## Avant de commencer

Sur la machine qui lance l'outil (macOS ou Linux, bash 3.2 ou plus récent) :

- un clone de ce dépôt, et `jq`, `curl` et la commande `barking` dans le `PATH` ;
- un accès ssh à chaque serveur par clé, sans invite (l'outil lance `ssh -o BatchMode=yes`) ;
- `gh`, connecté avec le droit de modifier les secrets et variables de `NaKoCorp/Website` ;
- une connexion IPv6, pour contrôler et publier les adresses IPv6 des serveurs : sans elle, elles ne répondent pas depuis la machine et restent hors du DNS (la commande le dit et sort en code 1) ;
- le jeton Cloudflare de la zone `nakocorp.com` (modification du DNS), dans `CLOUDFLARE_API_TOKEN` ou dans le trousseau macOS :

  ```sh
  security add-generic-password -s barking-fleet-cloudflare -a "$USER" -w
  ```

  L'outil le lit quand il en a besoin, et ne l'affiche ni ne l'écrit jamais.

Sur chaque serveur :

- Debian avec Docker et le plugin Compose ;
- les ports UDP 4433 (nœud), 4434 (relais de push) et 4435 (guichet) ouverts dans le pare-feu du serveur et dans le pare-feu réseau de l'hébergeur (chez OVH, une règle `4433-4435` de l'Edge Network Firewall). Ouvrez les trois sur chaque serveur, quels que soient ses rôles : un rôle peut alors passer sur n'importe quel serveur. L'outil contrôle chaque service depuis l'extérieur par une poignée de main QUIC épinglée sur l'identifiant du service, et ne publie jamais dans le DNS un service qui ne répond pas, ou qui répond avec une autre identité ;
- sudo sans mot de passe pour l'utilisateur ssh, pour les étapes de mise à jour du système. Un serveur qui demande un mot de passe est signalé et sauté pour ces étapes seulement.

## L'inventaire

L'inventaire vit hors de ce dépôt, dans `fleet.conf` du dépôt privé `Scripts` cloné à côté de celui-ci, ou dans le fichier que nomme `BARKING_FLEET`. Une ligne par serveur : la destination ssh, l'hébergeur et les rôles, séparés par des virgules. Un `#` ouvre un commentaire.

```text
# destination ssh          hébergeur rôles
debian@192.0.2.10          ovh       node,relay
debian@192.0.2.11          ovh       node,gate
admin@203.0.113.20         netcup    node,relay,gate
```

Les rôles sont `node`, `relay` et `gate`. L'outil trouve lui-même les adresses et l'identifiant de nœud de chaque serveur, et les garde en cache dans `fleet.state`, à côté de l'inventaire.

## Commandes

| Commande | Ce qu'elle fait |
|---|---|
| `fleet.sh check` | Lecture seule. Pour chaque serveur : les conteneurs qu'exigent ses rôles et le nombre de redémarrages de chacun, la version, le système (mises à jour en attente, redémarrage nécessaire, jours depuis le démarrage, version de Debian, `unattended-upgrades` installé et réglé). Les clés de relais, l'identité de guichet et les secrets de guichet sont les mêmes partout (sommes comparées) ; chaque guichet sert les mêmes clés de jour ; l'âge du secret en cours (un guichet migré d'une version d'avant les secrets n'en a pas avant le début du premier : la clé du jour dans `days/` suffit alors) ; les noms DNS portent exactement les bonnes adresses ; les listes `bootstrap` suivent l'inventaire ; le bulletin en ligne annonce `gate.barking.nakocorp.com:4435`. Sort en code 1 avec la liste complète dès qu'un point diffère. |
| `fleet.sh add SSH HÉBERGEUR RÔLES [--version V]` | Déploie les rôles sur un nouveau serveur (la release de `dist/` ; par défaut, la version que fait tourner la flotte), vérifie d'abord la release, copie les clés de relais ou l'identité et les secrets de guichet depuis une copie en marche, de conteneur à conteneur, compare leurs sommes, ajoute la ligne à l'inventaire, puis lance `apply`. Le tout premier guichet est créé par `barking-gate init`, et son entrée de bulletin est affichée. |
| `fleet.sh remove SSH [--yes]` | Retire le serveur du DNS, attend le TTL (60 s), arrête ses services, supprime ses volumes seulement avec `--yes` (sinon il affiche la commande), enlève la ligne, puis lance `apply`. Refuse de retirer le dernier relais ou le dernier guichet sans `--last-relay` ou `--last-gate`, et ne supprime jamais les volumes de la dernière copie (`--yes` est refusé avec ces options). |
| `fleet.sh set-roles SSH RÔLES` | Change les rôles d'un serveur : les rôles retirés quittent d'abord le DNS, puis s'arrêtent (leurs volumes sont gardés) ; les rôles ajoutés sont déployés comme avec `add`. Puis `apply`. |
| `fleet.sh apply` | Aligne la flotte sur l'inventaire : listes `bootstrap`, enregistrements DNS, secret `BARKING_SEEDS` et variable `BARKING_RELAY_ID` du site, réglages des mises à jour automatiques du système. Idempotent. Affiche la valeur `BARKING_BOOTSTRAP_NODES` pour l'app, puis lance `check`. |
| `fleet.sh deploy VERSION [--canary SSH]` | Vérifie la release de `dist/` (`scripts/verify-release.sh --from-dir dist`), la déploie sur un serveur témoin (par défaut, le premier qui porte un relais) et le contrôle, puis sur les autres serveurs un par un. Chaque relais et chaque guichet quitte le DNS avant sa mise à jour et y revient dès qu'il répond ; la seule copie d'un relais ou du guichet y reste, car un nom vide resterait en cache bien plus longtemps que la mise à jour. S'arrête au premier serveur en échec, qui reste hors du DNS. Termine par `apply`. |
| `fleet.sh rotate-gate-seed [--start JOUR] [--now]` | Tire un nouveau secret de guichet sur un guichet (`barking-gate seed-new`), le copie sur tous les autres et compare les sommes. Par défaut, le secret commence aujourd'hui + 15 : aucune clé en usage ne change. Un début plus proche est un changement d'urgence : il demande `--now`, et l'outil dit ce qu'il coupe. |
| `fleet.sh os-upgrade [SSH...] [--reboot]` | Met le système à jour tout de suite : pour chaque serveur, retrait du DNS, `apt-get full-upgrade` (Docker compris), redémarrage s'il est nécessaire (toujours avec `--reboot`), puis attente du nouveau démarrage, de ssh et des conteneurs, contrôle de chaque service depuis l'extérieur, et retour dans le DNS. Sans serveur, tous, en commençant par le même témoin que `deploy`. S'arrête au premier serveur qui ne revient pas. |

Lancez `fleet.sh` depuis le checkout de la version que vous déployez (`git checkout vX.Y.Z`) : le contrôle de release d'un checkout plus récent refuse les releases publiées sans l'agent des machines.

Chaque commande accepte `--dry-run`, qui affiche ce qui changerait et ne change rien, pas même le cache `fleet.state`. Codes de sortie : 0 succès, 2 usage ou inventaire invalide, 1 toute autre erreur.

## Listes bootstrap

Chaque nœud reçoit au plus 8 entrées bootstrap : les nœuds qui le suivent dans l'ordre des identifiants de nœud de l'inventaire, en reprenant au début. Les listes restent stables quand un serveur s'ajoute : la plupart des nœuds gardent la leur. `apply` ne réécrit une liste que si elle diffère, et ne redémarre que ce nœud.

## Mises à jour automatiques du système

`apply` installe `unattended-upgrades` là où il manque et écrit `/etc/apt/apt.conf.d/52barking-fleet` sur chaque serveur : listes de paquets quotidiennes et `unattended-upgrades` pour les dépôts Debian et Debian-Security et le dépôt de Docker (Docker Engine, containerd), avec un redémarrage automatique quand il est nécessaire. Chaque serveur redémarre à son heure : 02:00 UTC plus 20 minutes par rang dans l'inventaire, modulo 4 heures. Deux serveurs ne partagent jamais une heure tant qu'il y en a 12 ou moins ; au-delà, l'outil ne donne jamais la même heure aux deux seules copies d'un relais ou du guichet.

Un redémarrage automatique ne retire pas le serveur du DNS : pendant ces quelques minutes, les nœuds passent à la copie suivante. Le dépôt Docker reste hors des mises à jour automatiques, car une mise à jour de Docker Engine redémarre tous les conteneurs : passez par `os-upgrade`.

## Secrets

Les clés de relais, la clé APNs, l'identité de guichet et les secrets de guichet ne sont jamais écrits sur la machine du mainteneur : l'outil les transmet du volume d'un serveur à celui de l'autre par ses connexions ssh (ils ne traversent que sa mémoire) et compare leurs sommes SHA-256. Une copie dont les sommes diffèrent est supprimée, et son service n'est pas démarré.
