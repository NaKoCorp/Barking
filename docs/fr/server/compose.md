---
title: Docker Compose
description: Installer un nœud Barking, ou un nœud et le relais de push, avec Docker Compose et scripts/stack-init.sh, sur un serveur Linux ou un Mac.
---

[`deploy/compose.yaml`](../../../deploy/compose.yaml) fait tourner un `barking-node` et, derrière le profil `relay`, le relais `barking-push` qui réveille les iPhone par le service de notifications d'Apple (APNs). [`scripts/stack-init.sh`](../../../scripts/stack-init.sh) prépare tout une fois pour toutes : configuration, images, clés.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Votre relais verra l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

- **Tout le monde peut faire tourner un nœud.** Les réveils ne demandent aucun réglage sur le nœud : l'app iPhone indique à chaque nœud quel relais de push appeler.
- **Le relais de push concerne celui qui compile l'app iOS.** Son identité et sa clé de scellement sont intégrées à l'app : il ne sert que les builds qui les contiennent. NaKoCorp fait tourner le nœud et le relais pour ses propres builds.

Les deux doivent être joignables depuis internet : les compilations release de l'app et du client en ligne de commande refusent les adresses privées.

Ces étapes fonctionnent sur un Mac avec Docker Desktop (IPv4) et sur un serveur Linux avec Docker Engine (IPv4, IPv6 ou les deux, voir [Serveur IPv6](#serveur-ipv6)). Pour une machine sans Docker, voir [systemd](systemd.md).

## Récupérer une release vérifiée

Les images sont construites à partir des binaires statiques d'une release, et chaque binaire est vérifié contre `SHA256SUMS` pendant la construction.

1. **Téléchargez les fichiers de la release.** `barking-node-…`, `barking-push-…` si vous faites tourner le relais, et `SHA256SUMS`, dans `dist/` à la racine de votre clone. Prenez les binaires `aarch64` sur Apple silicon et les `x86_64` sur Intel.
2. **Vérifiez-les** avec `scripts/verify-release.sh`, comme l'explique [Vérifier une release](../security/verify.md).

Vous pouvez aussi compiler les binaires vous-même avec `scripts/repro-build.sh --target aarch64-unknown-linux-musl`.

## Lancer un nœud

```sh
scripts/stack-init.sh --version <version> --public-addr <ipv4-publique>:4433
docker compose -f deploy/compose.yaml up -d
docker compose -f deploy/compose.yaml exec node /barking-node status
```

`stack-init.sh` :

1. écrit `deploy/.env` et `deploy/config/barking-node.toml` ;
2. construit l'image ;
3. crée la clé du nœud dans le volume `barking_node-data` ;
4. affiche l'identifiant et l'adresse à publier.

`--public-addr` est l'adresse publique du serveur : `IPV4:PORT`, `[IPV6]:PORT`, ou une de chaque (passez l'option deux fois). Le nœud la publie dans sa fiche signée : ce ne peut donc pas être un nom DNS. Le script refuse une adresse privée, locale ou réservée, comme le nœud.

Le script refuse de tourner deux fois. Sans `--relay`, `--force` arrête le nœud et supprime son volume, donc la clé du nœud et les paquets stockés ; un relais en marche n'est pas touché. Si une exécution échoue, le script retire la configuration et les volumes qu'il a créés : vous pouvez le relancer sans `--force`.

Le conteneur du nœud tourne avec un système de fichiers racine en lecture seule, sans capacités et avec `restart: unless-stopped`, et ses journaux sont plafonnés à 3 fichiers de 10 Mo.

## Lancer un nœud et le relais de push

Il vous faut la clé d'authentification APNs (`.p8`) de l'app, son identifiant de clé et l'identifiant d'équipe Apple. Gardez la clé hors du dépôt, par exemple dans `~/.apple/`.

```sh
scripts/stack-init.sh --version <version> --public-addr <ipv4-publique>:4433 \
  --relay --relay-host relay.example.org \
  --apns-key ~/.apple/AuthKey_FGHIJ67890.p8 --team-id ABCDE12345 --key-id FGHIJ67890
docker compose -f deploy/compose.yaml --profile relay up -d
```

`--topic` indique l'identifiant de bundle de l'app s'il diffère de la valeur par défaut, `com.nakocorp.barking`. La clé du relais, sa clé de scellement et une copie du `.p8` se trouvent dans le volume `barking_relay-secrets`, et appartiennent à l'utilisateur du conteneur avec le mode `0600`. Le relais écoute sur le port UDP 4434.

Le script se termine par cinq lignes à mettre dans `apple/Local.xcconfig` :

```text
BARKING_RELAY_HOST = relay.example.org
BARKING_RELAY_PORT = 4434
BARKING_RELAY_ID = …
BARKING_RELAY_SEAL_ID = 3
BARKING_RELAY_SEAL_PUBLIC = …
```

La clé de scellement est une clé hybride X25519 et ML-KEM-768, sous l'identifiant 3, et sa clé publique compte 2 432 caractères hexadécimaux. Ces valeurs sont intégrées à l'app : changer d'hôte, de clé de relais ou de clé de scellement impose un nouveau build. Préférez un nom DNS stable (un DNS dynamique pour une connexion domestique) à une adresse IP. Voir [Relais de push](push.md#côté-app).

Il écrit aussi `[info] probe_relays` pour ce relais dans la configuration du nœud qu'il crée, pour que le nœud rende compte de l'état du lien ; s'il garde une configuration de nœud existante, il affiche plutôt la ligne à ajouter. Un nœud déjà en marche garde sa clé si vous ajoutez `--relay` plus tard.

> [!WARNING]
> `--relay --force` arrête toute la pile et supprime les deux volumes. Le relais reçoit alors une nouvelle identité et une nouvelle clé de scellement, et tous les builds installés cessent de recevoir des réveils jusqu'à ce qu'un nouveau build embarque les nouvelles valeurs de `Local.xcconfig`. Ne vous en servez que pour repartir de zéro.

## Héberger sur un Mac

- **Routeur.** Redirigez le port UDP 4433 (nœud) et, pour le relais, le port UDP 4434 vers le Mac. Donnez au Mac une adresse fixe sur le réseau local (réservation DHCP).
- **Adresse publique.** Une IP fixe est l'idéal. Avec une IP dynamique, donnez au relais un nom DNS dynamique (`--relay-host`) : les nœuds le résolvent à chaque réveil. Le `public_addr` du nœud, lui, est une IP : quand elle change, modifiez-la dans `deploy/config/barking-node.toml` puis lancez `docker compose -f deploy/compose.yaml up -d --force-recreate node`. Un simple `restart` peut garder l'ancien fichier, car les éditeurs le remplacent souvent. N'utilisez pas `--force`, qui supprime les clés.
- **Toujours allumé.** Empêchez la mise en veille (Réglages Système › Énergie, ou `sudo pmset -a sleep 0`), lancez Docker Desktop à l'ouverture de session et gardez le `restart: unless-stopped` des services.
- **Docker Desktop masque l'adresse des clients.** Les ports publiés passent par le proxy de Docker Desktop : les conteneurs voient probablement tous les pairs arriver de la même adresse interne. Les limites par adresse du nœud (`max_connections_per_ip`, 8 par défaut) s'appliquent alors à tous les pairs ensemble, et le nœud n'apprend pas l'existence des pairs qui se connectent à lui. Les limites par adresse du relais se comportent de la même façon. C'est acceptable pour un essai avec quelques appareils ; un nœud destiné au réseau public a sa place sous Linux avec Docker Engine, qui conserve l'adresse des pairs. Pour le vérifier sur votre Mac : lancez `docker run --rm -p 5000:5000/udp alpine nc -ulv -p 5000`, envoyez un datagramme depuis une machine extérieure et regardez l'adresse source affichée.
- **Journaux et état.** `docker compose -f deploy/compose.yaml logs -f relay`, `docker compose -f deploy/compose.yaml exec node /barking-node status`.

## Serveur IPv6

Sur un serveur Linux doté d'une adresse IPv6 publique, le nœud et le relais peuvent être joints en IPv6, seule ou à côté de l'IPv4 :

```sh
scripts/stack-init.sh --version <version> --public-addr 203.0.113.7:4433 --public-addr '[2001:db8:1::7]:4433'
```

Remplacez les adresses d'exemple par les vôtres : le script refuse les plages réservées à la documentation. Avec une adresse IPv6, le script met `BARKING_IPV6=true` dans `deploy/.env`, ce qui donne l'IPv6 au réseau Compose, et fait écouter les deux services sur `[::]`, qui accepte aussi l'IPv4. Docker Engine publie alors les ports sur l'IPv6 de la machine et conserve l'adresse source des pairs.

- **Docker Engine 27 ou plus récent.** Il attribue lui-même une plage d'adresses aux réseaux IPv6 et les filtre avec ip6tables. Avec un moteur plus ancien, activez `"ipv6": true` et `"ip6tables": true` dans `/etc/docker/daemon.json`, puis redémarrez Docker.
- **Pare-feu.** L'IPv6 n'a pas de redirection de port, mais le pare-feu de l'hébergeur ou de la machine bloque en général le trafic entrant. Ouvrez les ports UDP 4433 (nœud) et 4434 (relais) en IPv6, par exemple avec `ufw allow 4433/udp` et `ufw allow 4434/udp`, et dans l'interface de l'hébergeur.
- **Adresse stable.** Publiez l'adresse fixe du serveur, pas une adresse temporaire (de confidentialité). Si l'hébergeur change le préfixe, mettez à jour `public_addr` comme dans [Héberger sur un Mac](#héberger-sur-un-mac).
- **Hôte du relais.** `--relay-host` accepte un nom DNS, une adresse IPv4 ou une adresse IPv6 entre crochets. Un nom DNS avec des enregistrements A et AAAA est le meilleur choix : les nœuds des deux familles joignent le relais, et l'adresse peut changer sans nouveau build de l'app.
- **Sur un Mac,** la publication IPv6 de Docker Desktop n'est pas garantie. Préférez l'IPv4.

## Vérifier que le nœud joint son relais

Un nœud n'appelle que des adresses de relais publiques. Sur une machine qui héberge les deux, le nœud joint donc son propre relais par l'adresse publique du routeur, ce qui ne marche que si le routeur gère le NAT en épingle (aussi appelé NAT loopback).

1. **Démarrez la pile** avec le profil `relay`.
2. **Abonnez un téléphone.** Sur un iPhone qui fait tourner un build avec vos valeurs de `Local.xcconfig`, ouvrez l'app une fois.
3. **Envoyez un message depuis l'extérieur.** Depuis un réseau hors de chez vous (le partage de connexion d'un téléphone), envoyez un message à ce compte avec le client en ligne de commande `barking`.
4. **Surveillez le relais.** `docker compose -f deploy/compose.yaml logs -f relay` : sa ligne périodique `relay stats` doit compter le réveil (`wakes_in`, `sent`), et l'iPhone doit afficher une notification alors que l'app est fermée.

Si le nœud compte des réveils en échec alors que le relais est joignable depuis l'extérieur, le routeur ne fait pas de bouclage. Activez le NAT loopback dans ses réglages s'il le propose. Aucun contournement n'est fourni ici.

## Mettre à jour

1. **Récupérez la nouvelle release.** Vérifiez-la et placez-la dans `dist/`.
2. **Changez la version.** Modifiez `BARKING_VERSION` dans `deploy/.env`.
3. **Reconstruisez et redémarrez.**

   ```sh
   docker compose -f deploy/compose.yaml up -d --build
   ```

   Ajoutez `--profile relay` si vous faites tourner le relais. Les volumes, et donc les clés, sont conservés.

> [!IMPORTANT]
> Les versions au transport post-quantique ne communiquent pas avec les précédentes : mettez à jour ensemble tous les nœuds, le relais et l'app. Un relais installé par une version précédente a une clé de scellement X25519 (`seal1.key`) qu'il refuse désormais au démarrage : créez une nouvelle clé avec `seal-keygen` sous l'identifiant 3, listez-la dans `deploy/config/barking-push.toml` à la place de l'ancienne, publiez un build de l'app avec sa clé publique, puis détruisez l'ancien fichier. Voir [Changer de clé de scellement](push.md#changer-de-clé-de-scellement).

## Pour la suite

- [Relais de push](push.md) : changement de clé de scellement, répliques, ce que voient le relais et Apple.
- [Exploiter](operate.md) : état, journaux, sauvegardes.
