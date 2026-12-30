---
title: Exploiter
description: Faire tourner un nœud Barking au quotidien, de l'état, des pairs et des journaux aux mises à jour, sauvegardes et ressources utilisées.
---

Cette page couvre ce que vous faites une fois le nœud lancé : le vérifier, lire ses journaux, le mettre à jour, le sauvegarder et l'adapter à la machine.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Un relais voit l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

Dans les commandes ci-dessous, le nœud tourne en service systemd. Avec Docker, remplacez `barking-node` par `docker exec barking-node /barking-node` ; avec Compose, par `docker compose -f deploy/compose.yaml exec node /barking-node`.

## État

```sh
barking-node status --data-dir /var/lib/barking-node
```

Sur un nœud qui vient de démarrer, hors de la table de hachage :

<!-- x-release-please-start-version -->
```text
identifier  : HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ
version     : 0.17.0 (protocol 6)
packets     : 0
acks        : 0
bytes       : 0
peers       : 0
buckets     : 0 non-empty
responsible : table empty or disabled
replicated  : 0 bytes in the last hour
```
<!-- x-release-please-end -->

| Ligne | Signification |
|---|---|
| `identifier` | L'identifiant du nœud, à publier avec l'adresse publique. |
| `version` | Version du logiciel et version du protocole. |
| `packets`, `acks`, `bytes` | Messages et accusés de réception détenus, et les octets qu'ils occupent, comptés dans `storage_max_bytes`. |
| `peers`, `buckets` | Nœuds actifs de la table enregistrée, et nombre de parties de la table qui en contiennent au moins un. |
| `responsible` | Nombre de boîtes détenues dont ce nœud fait partie des responsables, ou `table empty or disabled`. |
| `replicated` | Octets envoyés aux autres nœuds par les passes de copie dans la dernière heure. |

`status` ouvre la base en lecture seule : il ne change rien, même pendant que le nœud tourne. Il ne lit pas la configuration : sans `--data-dir`, il regarde dans `/var/lib/barking-node`. Lancez-le sous l'utilisateur propriétaire du répertoire de données, car seul ce dernier peut lire `node.key`.

## Pairs

```sh
barking-node peers --data-dir /var/lib/barking-node
```

Une ligne par nœud actif de la table, le plus récemment vu en premier : son identifiant, depuis combien de temps il est connu, et il y a combien de temps il a été vu pour la dernière fois, en heures pleines.

```text
<identifiant>  age <n> h  seen <n> h ago
```

Aucune adresse n'est affichée. La liste vient du dernier enregistrement de la table, que le nœud fait toutes les 10 minutes et à son arrêt ; un nœud hors de la table n'affiche rien.

## Journaux

Le nœud écrit ses journaux sur la sortie d'erreur, sans horodatage (journald et Docker l'ajoutent). Avec systemd, `journalctl -u barking-node` ; avec Docker, `docker logs barking-node`.

Un nœud qui démarre hors de la table de hachage, puis s'arrête :

```text
 INFO barking_node: node HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ started
 WARN barking_node: [dht] without public_addr: table disabled, plain relay
 INFO barking_node::server: deposits accepted: 0, fetches: 0, expired purged: 0, refusals: none, open connections: 0 (peak 0), database operations peak: 1, response bytes peak: 0
 INFO barking_node: node stopped
```

Toutes les `log_interval_secs` secondes (60 par défaut), une ligne résume la période :

- `deposits accepted`, `fetches`, `expired purged` : paquets stockés, demandes de relève servies, paquets expirés retirés ;
- `refusals` : requêtes refusées, par motif, comme `RateLimited=3` ou `PowTooWeak=1`, ou `none` ;
- `open connections` et leur pic, le pic d'opérations sur la base et celui des octets de réponse en cours : comparez-les à vos limites ;
- `wake-ups: … sent, … failed, … dropped, rerouted: …`, s'il y en a eu : réveils transmis aux relais de push, abandonnés après une nouvelle tentative, perdus parce que la file était pleine, et envoyés à une autre réplique après un refus ;
- `replication: … passes, …`, si des passes de copie ont eu lieu.

Ce que les journaux ne contiennent jamais : adresses IP, boîtes aux lettres, identifiants de paquet, jetons. Les lignes propres au nœud ne portent que des compteurs, et les bibliothèques réseau sont filtrées : leurs messages `warn` et `error` sont gardés, sauf ceux de la couche UDP, qui peuvent contenir des adresses et sont coupés. Une panique affiche `internal error: panic (details omitted)`, sans détails, car ils pourraient contenir une adresse.

## Mettre à jour

1. **Récupérez et vérifiez la nouvelle release.** Lisez ses notes sur la [page des releases](https://github.com/NaKoCorp/Barking/releases), puis vérifiez le binaire ou l'image comme l'explique [Vérifier une release](../security/verify.md). Les images portent les tags `X.Y.Z`, `X.Y` et `latest` : épinglez `X.Y.Z`, ou mieux le digest, plutôt que `latest`.
2. **Remplacez le binaire ou l'image.**
   - systemd : `install -m 0755 barking-node /usr/local/bin/barking-node`, puis `systemctl restart barking-node`.
   - Docker : supprimez le conteneur et relancez-en un depuis le nouveau tag, avec le même volume. Voir [Docker](docker.md#mettre-à-jour).
   - Compose : changez `BARKING_VERSION` dans `deploy/.env`, puis `docker compose -f deploy/compose.yaml up -d --build`. Voir [Docker Compose](compose.md#mettre-à-jour).
3. **Vérifiez le journal.** `node <identifiant> started` avec le même identifiant, puis les compteurs périodiques.

La clé et la base sont conservées. Une base du schéma précédent (6, releases 0.13) est migrée au démarrage du nœud : les paquets qu'elle contient reçoivent des colonnes d'admission vides. D'ici là, `status` et `peers` s'arrêtent avec `incompatible database (schema_version 6)`. Une base du schéma 5 ou plus ancien (release 0.12 et avant) n'est plus migrée : le nœud s'arrête avec `incompatible database (schema_version 5)`. Gardez `node.key`, mettez `node.db` de côté et laissez le nœud en créer une nouvelle. Le nœud garde son identifiant ; les paquets de l'ancienne base ne sont pas repris.

Les versions au transport post-quantique ne se connectent qu'avec le groupe TLS hybride `X25519MLKEM768` : elles ne joignent ni n'acceptent les nœuds, relais et clients des versions précédentes. Quand vous passez à une telle version depuis une version précédente, mettez à jour ensemble vos nœuds et vos relais de push, et attendez-vous à ce que les clients des versions précédentes ne les joignent plus.

## Sauvegarder

| Fichier | À sauvegarder ? |
|---|---|
| `node.key` | Oui. C'est l'identité du nœud. Sans elle, le nœud reçoit un nouvel identifiant, et les clients qui connaissent l'ancien (dans leur vue enregistrée, ou par des cartes de contact qui le portent) ne le retrouvent plus à cette adresse. |
| `node.db` | Facultatif. Les paquets vivent 7 jours au plus et sont aussi détenus par les autres nœuds responsables ; la table des pairs se reconstruit d'elle-même. |
| `bulletin.json`, `bulletin-retired` | Facultatif. Le dernier bulletin de modération accepté et les identifiants des clés vues retirées, rechargés au démarrage pour qu'un redémarrage garde la règle d'admission ([admission](admission.md)). La relève suivante les remplace. |
| `relay-list-<identifiant de clé>.json` | Facultatif. La dernière [liste de relais signée](configuration.md#relay_lists) de chaque signataire, servie à nouveau après un redémarrage. Le téléchargement suivant la remplace. |

Gardez la copie de `node.key` privée : mode `0600`, lisible par vous seul. Le nœud refuse de démarrer si le groupe ou les autres peuvent lire `node.key`, et prévient s'ils peuvent lire le répertoire de données. Pour copier `node.db`, arrêtez d'abord le nœud : une copie prise pendant que SQLite écrit peut être incohérente.

Pour restaurer, remettez les deux fichiers dans le répertoire de données, au nom de l'utilisateur du service, en mode `0600`, et le répertoire en mode `0700`.

## Ressources

Les valeurs par défaut conviennent à un petit serveur. Pour un Raspberry Pi doté de 1 Gio de mémoire et d'une carte SD, la configuration d'exemple propose :

| Clé | Par défaut | Petit appareil |
|---|---|---|
| `storage_max_bytes` | 1 Gio | 256 Mio |
| `max_connections` | 1 000 | 200 |
| `max_response_bytes_in_flight` | 64 Mio | 16 Mio |
| `max_response_bytes_per_ip` | 4 Mio | 2 Mio |
| `max_db_jobs` | 64 | 16 |
| `[dht] replication_bytes_per_hour` | 512 Mio | 128 Mio |
| `[wake] max_subscriptions` | 1 000 000 | 100 000 |

La mémoire utilisée pour les réponses vaut environ le double de `max_response_bytes_in_flight`. Avec systemd, `MemoryMax=512M` dans l'unité plafonne tout le service ; avec Docker, `--memory`. Surveillez les pics dans la ligne de journal avant de baisser une limite : des refus `RateLimited` ou `NodeFull` signalent qu'une limite est atteinte.

Voir [Configuration](configuration.md) pour chaque clé, et [Réseau](network.md#ports-et-pare-feu) pour le pare-feu.

## Pour la suite

- [Dépannage](troubleshooting.md), quand quelque chose ne va pas.
- [Référence](reference.md), pour chaque commande.
