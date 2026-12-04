---
title: Ligne de commande
description: Le client en ligne de commande barking, ce qu'il fait, où il range votre identité et par où commencer.
---

`barking` est le client en ligne de commande. Il détient une identité, ses contacts et ses conversations, et fait circuler les paquets de deux façons : sous forme de fichiers `.pkt` que vous transportez vous-même, ou par des nœuds relais avec `barking sync`. Chaque étape (inviter, accepter, envoyer, synchroniser) est une commande à part entière, ce qui en fait un bon outil pour comprendre le fonctionnement de Barking et pour écrire des tests.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Avant de commencer

- **Installez le binaire.** Prenez-le dans une release ou compilez-le avec `cargo` : voir [Installer](../start/install.md). Le binaire s'appelle `barking`.
- **Lisez les concepts.** Identité, carte de contact, boîte aux lettres, paquet et relais sont définis une fois pour toutes dans [Concepts](../start/concepts.md) ; ces pages emploient les mêmes mots.

## Comment fonctionne le client

Chaque identité vit dans un répertoire de données, `~/.barking` par défaut. `--home <dossier>` en désigne un autre : c'est ainsi que l'on garde deux identités côte à côte sur une même machine. Le répertoire contient une base de données chiffrée et le sel qui sert à dériver sa clé de votre phrase de passe. Voir [Répertoire de données](reference.md#répertoire-de-données).

Chaque commande qui ouvre la base demande la phrase de passe. Si la variable d'environnement `BARKING_PASSPHRASE` est définie, elle remplace la saisie.

Les commandes qui produisent des paquets les écrivent dans le dossier indiqué par `--out`, un fichier `.pkt` par paquet. Ces mêmes paquets restent aussi dans la file d'envoi du client, pour que `barking sync` puisse les déposer sur les relais. Vous choisissez le transport : les fichiers, la synchronisation, ou les deux.

Une commande qui échoue affiche une ligne sur la sortie d'erreur et se termine avec le code 1. Voir [Codes de sortie](reference.md#codes-de-sortie).

## Dans cette section

| Page | Contenu |
|---|---|
| [Votre première conversation](first-conversation.md) | Deux identités sur une machine, de `init` jusqu'au message distribué. |
| [Identité](identity.md) | `init`, `recover`, `whoami`, `card`. |
| [Contacts](contacts.md) | Ajouter, inviter, demandes, alias, codes de sécurité, retirer. |
| [Messages](messages.md) | `send`, `receive`, `messages`, `outbox`, `sync`, `log`. |
| [Appareils](devices.md) | Lier un deuxième appareil à la même identité. |
| [Nœuds relais](nodes.md) | `node add`, `node list`, `node remove`, et comment le client trouve les relais. |
| [Paquets à la main](by-hand.md) | Faire circuler les paquets sur une clé USB ou par e-mail, sans relais. |
| [Recensement du réseau](census.md) | `census` : la liste publique des nœuds qui répondent. |
| [Référence](reference.md) | Chaque commande et chaque option, variables d'environnement, répertoire de données, codes de sortie. |
