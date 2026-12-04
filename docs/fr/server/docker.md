---
title: Docker
description: Faire tourner un nœud relais Barking depuis l'image de conteneur publiée, avec un volume pour sa clé et sa base, et un fichier de configuration.
---

Chaque release publie une image de conteneur de `barking-node`. Cette page lance un nœud à partir de cette image sur un serveur Linux équipé de Docker Engine. Pour faire tourner un nœud et le relais de push ensemble, ou sur un Mac, voir [Docker Compose](compose.md).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Votre relais verra l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

## Lancer un nœud

1. **Créez l'identité.** `init` génère la clé du nœud et la base dans un volume nommé, puis affiche l'identifiant du nœud :

   ```sh
   docker run --rm -v barking-node:/var/lib/barking-node ghcr.io/nakocorp/barking-node:<version> init
   ```

   L'identité doit résoudre une petite énigme (20 bits), ce qui prend quelques secondes. Notez l'identifiant : les clients en ont besoin, avec votre adresse publique, pour ajouter votre nœud.

2. **Écrivez un fichier de configuration.** Sans lui, le nœud tourne avec les valeurs par défaut : il écoute sur `[::]:4433` et reste un simple relais, hors de la table de hachage. Pour rejoindre la table, donnez-lui l'adresse publique de votre serveur :

   ```toml
   listen = ["[::]:4433"]
   data_dir = "/var/lib/barking-node"

   [dht]
   public_addr = ["203.0.113.7:4433"]
   ```

   Remplacez l'adresse d'exemple par la vôtre. Chaque clé est décrite dans [Configuration](configuration.md) ; l'exemple complet est [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml).

3. **Démarrez le nœud.** Montez la configuration en lecture seule et passez-la à `run` :

   ```sh
   docker run -d --name barking-node --restart unless-stopped \
     -v barking-node:/var/lib/barking-node \
     -v ./barking-node.toml:/etc/barking-node.toml:ro \
     -p 4433:4433/udp \
     ghcr.io/nakocorp/barking-node:<version> run --config /etc/barking-node.toml
   ```

4. **Vérifiez.** Le journal commence par `node <identifiant> started`, puis affiche une ligne de compteurs par minute :

   ```sh
   docker logs barking-node
   docker exec barking-node /barking-node status
   ```

   `status` lit la base sans la modifier ; voir [Exploiter](operate.md#état) pour ce qu'il affiche.

5. **Ouvrez le pare-feu.** Les clients et les autres nœuds joignent le nœud sur le port UDP 4433. Voir [Réseau](network.md#ports-et-pare-feu).

## Les images

| Image | Contenu |
|---|---|
| `ghcr.io/nakocorp/barking-node` | Le binaire statique `barking-node` de la release. |
| `ghcr.io/nakocorp/barking-push` | Le binaire statique `barking-push` et les certificats racines, pour le [relais de push](push.md). |

Les deux sont construites pour `linux/amd64` et `linux/arm64`, avec les tags `X.Y.Z`, `X.Y` et `latest` ; une pré-release (`X.Y.Z-rc.N`) n'a que son tag exact. Une image ne contient que le binaire, sur une base vide (ni shell, ni libc, ni gestionnaire de paquets), et tourne sous l'utilisateur non privilégié `65532`. Les versions publiées sont listées sur la [page des releases](https://github.com/NaKoCorp/Barking/releases).

Pour vérifier qu'une image a bien été construite par le workflow de release, et pour la lancer par son digest plutôt que par son tag, voir [Vérifier une release](../security/verify.md#images-de-conteneur).

## Durcir le conteneur

L'image n'a besoin d'aucune capacité et n'écrit que dans son volume de données. [`deploy/compose.yaml`](../../../deploy/compose.yaml) la lance avec un système de fichiers racine en lecture seule, sans capacités, sans élévation de privilèges et avec un `tmpfs` sur `/tmp`. Les mêmes options pour `docker run` :

```sh
docker run -d --name barking-node --restart unless-stopped \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  -v barking-node:/var/lib/barking-node \
  -v ./barking-node.toml:/etc/barking-node.toml:ro \
  -p 4433:4433/udp \
  ghcr.io/nakocorp/barking-node:<version> run --config /etc/barking-node.toml
```

Sur une machine qui tourne pendant des mois, plafonnez aussi la taille des journaux du conteneur (Compose en garde 3 fichiers de 10 Mo).

## IPv6

Sous Linux, `[::]` accepte aussi l'IPv4 quand `net.ipv6.bindv6only=0`, le réglage habituel. Pour que Docker publie le port sur l'IPv6 de la machine et conserve l'adresse source des pairs, le réseau du conteneur doit avoir l'IPv6. Un simple `docker run` utilise le pont par défaut, qui n'a pas d'IPv6 sauf si vous activez `"ipv6": true` (et, avant Engine 27, `"ip6tables": true`) dans `/etc/docker/daemon.json`. Sinon, créez un réseau avec `docker network create --ipv6 barking` et ajoutez `--network barking` aux commandes ci-dessus. [Docker Compose](compose.md#serveur-ipv6) fait ce réglage pour vous.

## Construire l'image vous-même

[`docker/node.Dockerfile`](../../../docker/node.Dockerfile) prend comme contexte de construction un répertoire de release (les binaires et leur `SHA256SUMS`), vérifie le binaire de l'architecture cible contre `SHA256SUMS` et le copie sur une base vide :

```sh
docker build -f docker/node.Dockerfile --build-arg VERSION=<version> -t barking-node dist
```

Vérifiez d'abord les fichiers de la release avec `scripts/verify-release.sh`, comme l'explique [Vérifier une release](../security/verify.md). Pour les deux architectures d'un coup, le répertoire de release contient les deux binaires :

```sh
docker buildx build --platform linux/amd64,linux/arm64 -f docker/node.Dockerfile \
  --build-arg VERSION=<version> dist
```

[`docker/push.Dockerfile`](../../../docker/push.Dockerfile) fait de même pour `barking-push`, avec des certificats racines épinglés, tirés du contexte nommé `apk` :

```sh
docker build -f docker/push.Dockerfile --build-context apk=docker/apk \
  --build-arg VERSION=<version> -t barking-push dist
```

## Mettre à jour

La clé et la base se trouvent dans le volume : un nouveau conteneur garde donc l'identité du nœud.

```sh
docker pull ghcr.io/nakocorp/barking-node:<nouvelle-version>
docker stop barking-node && docker rm barking-node
```

Relancez-le ensuite comme à l'étape 3, avec la nouvelle version. Une base du schéma précédent est migrée au démarrage du nœud. Voir [Exploiter](operate.md#mettre-à-jour).

## Pour la suite

- [Réseau](network.md), pour rejoindre la table de hachage et apparaître sur la carte.
- [Exploiter](operate.md), pour les vérifications au quotidien.
