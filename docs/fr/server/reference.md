---
title: Référence
description: Chaque commande et chaque option de barking-node et barking-push, leurs fichiers et leurs codes de sortie.
---

Cette page liste chaque commande de `barking-node` et `barking-push` 0.10.0, avec son synopsis et ses options. `<programme> <commande> --help` affiche les mêmes synopsis ; les deux programmes acceptent aussi `--version` et `-V`.

## barking-node

### barking-node init

```text
barking-node init [--data-dir <DATA_DIR>] [--config <CONFIG>]
```

Génère l'identité du nœud (une clé Ed25519 qui résout une énigme de 20 bits, ce qui prend quelques secondes), l'écrit dans `node.key` en mode `0600`, crée `node.db` en mode `0600`, puis affiche l'identifiant et l'adresse d'écoute. Crée le répertoire de données en mode `0700` s'il n'existe pas. Refuse si le répertoire contient déjà `node.key` ou `node.db`. En cas d'échec, retire ce qu'elle a créé : on peut la relancer.

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Répertoire de données. Par défaut : `data_dir` de la configuration, sinon `/var/lib/barking-node`. |
| `--config <CONFIG>` | Fichier de configuration, lu pour `data_dir` et pour l'adresse d'écoute affichée. |

```text
Searching for an identity (20-bit puzzle, a few seconds)…
identifier  : HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ
address     : 127.0.0.1:47433

To publish: the identifier above and the public address (host or IP) of the server with the listen port (127.0.0.1:47433 is the configured local address).
```

### barking-node run

```text
barking-node run [--config <CONFIG>]
```

Fait tourner le nœud jusqu'à recevoir `SIGTERM` ou `SIGINT`. Lit la clé et ouvre la base dans `data_dir` ; recrée un `node.db` vide (mode `0600`) s'il manque, et migre une base d'une release plus ancienne. Écrit ses journaux sur la sortie d'erreur. Voir [Configuration](configuration.md) et [Exploiter](operate.md#journaux).

| Option | Description |
|---|---|
| `--config <CONFIG>` | Fichier de configuration. Sans lui, chaque clé prend sa valeur par défaut. |

### barking-node status

```text
barking-node status [--data-dir <DATA_DIR>]
```

Affiche l'identifiant, la version, les paquets, accusés de réception et octets détenus, la taille de la table enregistrée, le nombre de boîtes détenues dont le nœud est responsable, et les octets recopiés dans la dernière heure. Ouvre la base en lecture seule : peut tourner à côté de `run`. Voir [État](operate.md#état).

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Répertoire de données. Par défaut : `/var/lib/barking-node` ; la configuration n'est pas lue. |

### barking-node peers

```text
barking-node peers [--data-dir <DATA_DIR>]
```

Affiche les nœuds actifs de la table enregistrée, le plus récemment vu en premier : identifiant, ancienneté et dernier contact, en heures. Aucune adresse. Voir [Pairs](operate.md#pairs).

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Répertoire de données. Par défaut : `/var/lib/barking-node` ; la configuration n'est pas lue. |

## barking-push

### barking-push run

```text
barking-push run --config <CONFIG>
```

Fait tourner le relais de push jusqu'à recevoir `SIGTERM` ou `SIGINT`, puis laisse finir les envois en cours, 10 secondes au plus. Vérifie au démarrage que les fichiers de clé sont privés et que la machine dispose de certificats racines. Voir [Relais de push](push.md).

| Option | Description |
|---|---|
| `--config <CONFIG>` | Fichier de configuration. Obligatoire. |

### barking-push keygen-seal

```text
barking-push keygen-seal --out <OUT> --id <ID>
```

Écrit une nouvelle clé de scellement X25519 (le secret brut de 32 octets, mode `0600`) et affiche son identifiant et sa clé publique en hexadécimal, pour les `BARKING_RELAY_SEAL_ID` et `BARKING_RELAY_SEAL_PUBLIC` de l'app. N'écrase jamais un fichier.

| Option | Description |
|---|---|
| `--out <OUT>` | Fichier à créer. Obligatoire. |
| `--id <ID>` | Identifiant de la clé, de 0 à 255, unique parmi les clés de `seal_keys`. Obligatoire. |

```text
id         : 1
public key : cc225f313207616a58574dead64a3455448324ea25051a07b6588b5f45013b63
```

### barking-push keygen-node

```text
barking-push keygen-node --out <OUT>
```

Écrit une nouvelle identité de relais (au format des clés de nœud, mode `0600`) et affiche son identifiant de nœud, pour le `BARKING_RELAY_ID` de l'app et pour `[info] probe_relays` sur les nœuds. N'écrase jamais un fichier.

| Option | Description |
|---|---|
| `--out <OUT>` | Fichier à créer. Obligatoire. |

```text
Searching for an identity (20-bit puzzle, a few seconds)...
node id : 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q
```

## Fichiers

| Programme | Fichier | Contenu |
|---|---|---|
| `barking-node` | `<data_dir>/node.key` | Clé secrète du nœud, texte en base32, mode `0600`. |
| `barking-node` | `<data_dir>/node.db` | Base SQLite, mode `0600`. |
| `barking-node` | `/etc/barking-node.toml` | Configuration, par convention ([exemple](../../deploy/barking-node.toml)). |
| `barking-push` | `node_key_file` | Identité du relais, texte en base32, mode `0600`. |
| `barking-push` | fichiers de `seal_keys` | Secrets X25519 bruts de 32 octets, mode `0600`. |
| `barking-push` | `[apns] key_file` | Clé d'authentification APNs, mode `0600`. |
| `barking-push` | `/etc/barking-push/barking-push.toml` | Configuration, par convention ([exemple](../../deploy/barking-push.toml.example)). |

## Codes de sortie

| Code | Signification |
|---|---|
| `0` | Succès, ou arrêt propre après un signal. |
| `1` | Erreur. Une ligne qui commence par `error:` sur la sortie d'erreur. |
| `2` | Ligne de commande invalide (option inconnue, valeur manquante). |
