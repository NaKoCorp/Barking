---
title: Serveur
description: Ce que fait un nœud relais Barking, ce qu'il garde sur disque, ce qu'il n'écrit jamais, et les façons d'en faire tourner un.
---

Un nœud relais, c'est le programme `barking-node`. Il garde les paquets scellés dans leurs boîtes aux lettres jusqu'à ce que leur destinataire vienne les chercher ou qu'ils expirent, et il participe à la table de hachage qui permet aux clients de trouver les nœuds responsables d'une boîte aux lettres. Tout le monde peut en faire tourner un. Cette section explique comment installer, configurer et exploiter un nœud, ainsi que le relais de push facultatif (`barking-push`) qui réveille les iPhone.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Un relais voit l'adresse IP des clients qui s'y connectent, et un relais responsable de la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Un client continue de demander chaque boîte quotidienne pendant 10 jours (les 8 jours précédents, le jour même et le lendemain) : un relais peut faire ces recoupements sur toute cette période. Faire tourner un relais vous met dans cette position vis-à-vis de ceux qui l'utilisent. Voir [Sécurité](../security/index.md).

<!-- figure: relay-in-the-network -->

## Ce que fait un nœud

- **Il stocke des paquets.** Un client dépose un paquet scellé dans une boîte aux lettres ; le nœud vérifie sa forme, sa date d'expiration et sa preuve de travail, puis le garde. Le client qui demande cette boîte reçoit les paquets qui y attendent. Le nœud ne peut pas les ouvrir.
- **Il garde les accusés de réception.** Quand un destinataire accuse réception d'un message, l'accusé remplace le message sur le nœud.
- **Il rejoint la table de hachage.** Avec une adresse publique dans `[dht] public_addr`, le nœud publie une fiche signée, répond aux recherches et recopie les paquets des boîtes dont il est responsable vers les autres nœuds responsables (5 par boîte). Sans adresse publique, il reste un simple relais. Voir [Réseau](network.md).
- **Il envoie des réveils.** Un iPhone peut laisser un jeton de réveil scellé sur le nœud qui tient sa boîte aux lettres. Quand un message y arrive, le nœud transmet le jeton au relais de push désigné par l'app. Le nœud ne peut pas ouvrir le jeton. Voir [Relais de push](push.md).
- **Il vérifie l'admission.** À partir du protocole 9, un message déposé porte un jeton du guichet d'admission de NakoCorp, que le nœud vérifie avec les clés de jour du bulletin ; le nœud relaie aussi les demandes de jetons scellées vers le guichet. Voir [Admission](admission.md).
- **Il répond à `Info`.** Un bilan public (version, remplissage du nœud par grands paliers, origine) que l'app affiche dans sa liste de nœuds. Voir [Configuration](configuration.md#info).

Les clients joignent le nœud en QUIC, sur le port UDP 4433 par défaut, et vérifient son identité d'après son identifiant de nœud : aucune autorité de certification n'intervient.

## Ce que garde un nœud

Tout se trouve dans le répertoire de données, `/var/lib/barking-node` par défaut :

| Fichier | Contenu |
|---|---|
| `node.key` | La clé secrète Ed25519 du nœud, en mode `0600`. L'identifiant du nœud en découle. La perdre, c'est changer d'identité. |
| `node.db` | Une base SQLite, en mode `0600` : paquets et accusés de réception, fiches signées des autres nœuds (avec leurs adresses publiques), abonnements aux réveils (jetons scellés et relais à appeler), et les emplacements de sauvegarde chiffrés que l'app iPhone peut garder sur les relais. Elle note aussi des horaires : l'arrivée de chaque paquet (`received_at`), le dernier réveil envoyé pour chaque abonnement (`last_wake`), et la première et la dernière fois que chaque pair a été vu. |

Durées de conservation :

- Un paquet expire 7 jours après avoir été scellé. Un nœud refuse un paquet dont l'expiration tombe plus de 7 jours et 1 heure plus tard, et purge lui-même les paquets expirés.
- Un accusé de réception est gardé jusqu'à la plus tardive de sa propre expiration et de celle du message qu'il a remplacé : le message ne peut pas revenir.
- Un emplacement de sauvegarde est gardé 90 jours après sa dernière écriture.
- Le stockage est plafonné par `storage_max_bytes` (1 Gio par défaut).

## Ce qu'un nœud n'écrit jamais

- **Aucune adresse IP dans ses journaux.** Les journaux ne contiennent que des compteurs agrégés, une fois par minute par défaut. Voir [Exploiter](operate.md#journaux).
- **Aucune adresse de client dans sa base.** Les seules adresses présentes dans `node.db` sont celles que les autres nœuds publient dans leur propre fiche.
- **Aucun contenu lisible.** Paquets, jetons de réveil et emplacements de sauvegarde sont scellés par les clients.

Un nœud tient bien des compteurs de connexions par adresse en mémoire, pour appliquer ses limites, et le système d'exploitation comme tout pare-feu placé devant voient passer le trafic. Le relais de quelqu'un d'autre peut faire tourner un logiciel modifié : ce qu'il garde vous échappe.

## Façons de faire tourner un nœud

<!-- figure: deploy-topologies -->

| Page | Pour quel cas |
|---|---|
| [Docker](docker.md) | Un serveur Linux avec Docker : l'image publiée, un conteneur. |
| [Docker Compose](compose.md) | Un nœud, ou un nœud et le relais de push, installés par un script ; y compris l'hébergement sur un Mac. |
| [systemd](systemd.md) | Le binaire statique en service système durci, sans Docker. |

Ensuite :

- [Configuration](configuration.md) : chaque clé de `barking-node.toml`, avec sa valeur par défaut et une valeur pour petit appareil.
- [Réseau](network.md) : rejoindre la table de hachage, apparaître sur la carte du réseau, ouvrir le pare-feu.
- [Exploiter](operate.md) : état, pairs, journaux, mises à jour, sauvegardes, ressources.
- [Relais de push](push.md) : `barking-push` et le service de notifications d'Apple.
- [Admission](admission.md) : les jetons d'admission, le mode ouvert, et ce que voit le guichet.
- [Flotte NakoCorp](fleet.md) : comment NakoCorp fait tourner ses propres nœuds, relais et guichets avec `scripts/fleet.sh`.
- [Machine hébergée](machine.md) : un serveur auquel personne ne peut se connecter, ce que contiennent ses rapports, et ce qui reste possible.
- [Dépannage](troubleshooting.md) : les messages d'erreur et ce qu'ils veulent dire.
- [Référence](reference.md) : chaque commande et chaque option de `barking-node` et `barking-push`.
