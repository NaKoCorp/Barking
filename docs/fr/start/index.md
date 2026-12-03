---
title: Démarrer
description: Ce qu'est Barking, ce qu'il n'est pas encore, et par où commencer selon ce que vous voulez faire.
---

Barking est une messagerie open source, chiffrée de bout en bout, qui ne dépend d'aucun serveur central. Les messages voyagent sous forme de paquets scellés : par des nœuds relais que chacun peut faire tourner, ou à la main, en fichiers sur une clé USB ou dans un e-mail.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Ne vous en servez pas pour des communications sensibles.

## Ce qu'est Barking

- **Des conversations chiffrées à deux.** Chaque session s'ouvre par un accord de clés post-quantique (PQXDH, X25519 et ML-KEM-768), puis passe par un Double Ratchet. Un message texte fait au plus 4 000 octets en UTF-8.
- **Une identité qui vous appartient.** C'est une paire de clés tirée d'une phrase de récupération de 24 mots. Ni numéro de téléphone, ni adresse e-mail, ni compte sur un serveur.
- **Des relais qui ne peuvent pas lire ce qu'ils transportent.** Un nœud relais (`barking-node`) conserve les paquets chiffrés jusqu'à ce que leur destinataire vienne les chercher ou qu'ils expirent. Les relais se trouvent entre eux par une table de hachage distribuée et se recopient les paquets.
- **Plusieurs appareils par identité.** Jusqu'à huit appareils partagent une même identité et synchronisent contacts et messages.
- **Deux façons de faire circuler les paquets.** `barking sync` envoie et reçoit par les relais. Sans réseau, les fichiers `.pkt` se transportent comme vous voulez.

## Ce qu'il n'est pas encore

- **Pas audité.** Aucun audit de sécurité externe n'a eu lieu. Le code est public et peut être relu.
- **Pas anonyme vis-à-vis des relais.** Un relais voit l'adresse IP d'où vous vous connectez et les boîtes aux lettres que vous lui demandez. Masquer l'adresse des clients (Tor ou un mixnet) figure dans la feuille de route, pas dans le code. Voir [Limites](limits.md).
- **Ni groupes, ni pièces jointes.** Barking gère des conversations entre deux personnes.
- **Pas d'app Android.** L'app iPhone n'est pas encore sortie sur l'App Store : vous pouvez la compiler depuis les sources. Voir [Installer](install.md#app-iphone).

## De quoi il est fait

| Élément | Rôle |
|---|---|
| `barking` | Le client en ligne de commande : identité, contacts, messages, appareils, relais. |
| `barking-node` | Le nœud relais : il stocke les paquets scellés et répond aux clients en QUIC. |
| `barking-push` | Un relais sans état qui transforme des jetons de réveil scellés en notifications Apple, pour qu'un iPhone se réveille à l'arrivée d'un message. |
| L'app iPhone | Le même cœur que le client en ligne de commande, avec une interface pour iOS. |

## Par où commencer

- Pour comprendre les mots employés partout dans cette documentation (identité, carte, boîte aux lettres, paquet, relais), lisez [Concepts](concepts.md).
- Pour obtenir les binaires, les vérifier ou les compiler, rendez-vous sur [Installer](install.md).
- Ce que Barking protège, et ce qu'il ne protège pas, se trouve dans [Limites](limits.md), puis dans [Sécurité](../security/index.md).
- Pour échanger un premier message depuis le terminal, suivez [Votre première conversation](../cli/first-conversation.md).
- Pour faire tourner un relais, commencez par [Faire tourner un relais](../server/index.md).
- Pour l'app iPhone, voir [L'app iPhone](../app/index.md).
