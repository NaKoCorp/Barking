---
title: systemd
description: Installer le binaire barking-node en service systemd durci, avec son utilisateur, son répertoire de données et sa configuration, puis vérifier le résultat.
---

Cette page installe le binaire statique `barking-node` d'une release en service systemd sous Linux, sans Docker. L'unité est [`docs/deploy/barking-node.service`](../../deploy/barking-node.service), et la configuration qu'elle utilise est [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Votre relais verra l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

## Avant de commencer

- **Un binaire vérifié.** Téléchargez `barking-node-<version>-x86_64-unknown-linux-musl` (ou `aarch64-…`) et `SHA256SUMS` depuis la [page des releases](https://github.com/NaKoCorp/Barking/releases), et vérifiez-les comme l'explique [Vérifier une release](../security/verify.md). Le binaire est statique : il n'a besoin d'aucune bibliothèque de la machine.
- **Les deux fichiers de `docs/deploy`.** [`barking-node.service`](../../deploy/barking-node.service) et [`barking-node.toml`](../../deploy/barking-node.toml).

## Installer

1. **Créez l'utilisateur du service.** Un compte système sans shell, dont le répertoire personnel est le répertoire de données :

   ```sh
   useradd --system --home-dir /var/lib/barking-node --shell /usr/sbin/nologin barking-node
   ```

2. **Installez le binaire.**

   ```sh
   install -m 0755 barking-node /usr/local/bin/barking-node
   ```

3. **Créez le répertoire de données.** Seul l'utilisateur du service peut y entrer :

   ```sh
   install -d -m 0700 -o barking-node -g barking-node /var/lib/barking-node
   ```

4. **Installez la configuration.** Modifiez-la d'abord : au minimum `[dht] public_addr`, pour rejoindre la table de hachage (voir [Réseau](network.md)).

   ```sh
   install -m 0644 barking-node.toml /etc/barking-node.toml
   ```

5. **Créez l'identité.** Sous l'utilisateur du service, pour que la clé et la base lui appartiennent :

   ```sh
   sudo -u barking-node barking-node init --data-dir /var/lib/barking-node
   ```

   `init` affiche l'identifiant du nœud et l'adresse d'écoute locale. Publiez l'identifiant avec l'IP publique du serveur et le port d'écoute.

6. **Installez et démarrez l'unité.**

   ```sh
   install -m 0644 barking-node.service /etc/systemd/system/
   systemctl daemon-reload && systemctl enable --now barking-node
   ```

## Vérifier l'installation

Au premier déploiement sur une machine, avant d'annoncer le nœud :

```sh
systemd-analyze verify /etc/systemd/system/barking-node.service
```

Aucune sortie : pas de directive inconnue, et `ExecStart` a été trouvé.

```sh
systemd-analyze security barking-node.service
```

L'exposition globale doit rester nettement sous 5.0 (MEDIUM). Examinez toute directive signalée comme plus faible que dans l'unité fournie.

```sh
systemctl start barking-node && journalctl -u barking-node -n 20
```

Le journal affiche `node <identifiant> started`, puis les compteurs périodiques, sans boucle de redémarrage.

```sh
stat -c '%a %U' /var/lib/barking-node /var/lib/barking-node/node.key /var/lib/barking-node/node.db
```

Résultat attendu : `700`, `600` et `600`, tous appartenant à `barking-node`.

## Ce que fait l'unité

Le service lance `barking-node run --config /etc/barking-node.toml` sous `barking-node`, le redémarre 5 secondes après un échec et le confine :

- **Chemins en écriture.** Uniquement `/var/lib/barking-node` (`StateDirectory`, mode `0700`). Le reste du système est en lecture seule (`ProtectSystem=strict`), les répertoires personnels sont masqués, `/tmp` est privé.
- **Aucun privilège.** Aucune capacité (`CapabilityBoundingSet=` est vide) et `NoNewPrivileges`. Le port 4433 est au-dessus de 1024 : aucune capacité n'est nécessaire.
- **Familles réseau.** `AF_INET`, `AF_INET6`, et `AF_UNIX`, dont la gestion des signaux du runtime asynchrone a besoin au démarrage.
- **Isolation du noyau et des processus.** Les réglages du noyau, ses modules, ses journaux et l'horloge sont protégés, les autres processus sont invisibles, les espaces de noms et l'ordonnancement temps réel sont refusés, et la mémoire inscriptible ne peut pas devenir exécutable.
- **Fichiers.** `UMask=0077`, pour que tout ce que crée le nœud soit privé ; `LimitNOFILE=4096`.

Deux lignes sont en commentaire :

- `SystemCallFilter=@system-service` : testez-la sur une vraie machine avant de l'activer, car un appel système manquant tue le processus.
- `MemoryMax=512M` : un plafond de mémoire pour les petits appareils comme un Raspberry Pi. Voir [Exploiter](operate.md#ressources).

## Le relais de push

[`barking-push.service`](../../deploy/barking-push.service) installe le relais de push de la même façon : un utilisateur `barking-push`, des clés dans `/etc/barking-push`, et une unité qui n'écrit rien du tout. Les étapes sont dans [Relais de push](push.md#faire-tourner-le-relais-avec-systemd).

Si le nœud et le relais de push tournent sur la même machine, donnez-leur des ports différents : les deux exemples écoutent sur 4433. Compose utilise 4434 pour le relais.

## Pour la suite

- [Configuration](configuration.md), pour chaque clé de `/etc/barking-node.toml`.
- [Exploiter](operate.md), pour l'état, les journaux et les mises à jour.
