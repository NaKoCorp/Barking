---
title: Réseau
description: Rejoindre la table de hachage de Barking avec une adresse publique, la recopie des paquets entre nœuds, la carte du réseau et les ports à ouvrir.
---

Un nœud doté d'une adresse publique rejoint la table de hachage que forment les relais. Les clients s'en servent pour trouver les nœuds responsables d'une boîte aux lettres, et ces nœuds se recopient les paquets. Cette page explique comment la rejoindre, ce que fait le nœud une fois dedans, et quoi ouvrir dans le pare-feu.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Un relais voit l'adresse IP des clients qui s'y connectent, et un relais responsable de la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Un client continue de demander chaque boîte quotidienne pendant 10 jours (les 8 jours précédents, le jour même et le lendemain) : un relais peut faire ces recoupements sur toute cette période. `barking-node` n'écrit aucune adresse IP dans ses journaux, mais personne ne peut vérifier ce que fait tourner le relais de quelqu'un d'autre. Voir [Sécurité](../security/index.md).

## Rejoindre la table de hachage

1. **Indiquez l'adresse publique.** Dans la configuration, donnez l'adresse par laquelle internet joint le nœud, avec le port d'écoute :

   ```toml
   [dht]
   public_addr = ["203.0.113.7:4433"]
   ```

   Une adresse IPv4, une adresse IPv6, ou une de chaque. Ce doit être une adresse IP (elle entre dans une fiche signée), et une adresse routable. Chaque famille doit avoir une adresse d'écoute qui la sert : sous Linux, `[::]` sert les deux. Voir [Configuration](configuration.md#dht).

2. **Donnez-lui un point d'entrée.** Au démarrage, le nœud contacte les pairs qu'il a enregistrés. Quand moins de 3 répondent, il essaie la liste intégrée au binaire (les relais publics du mainteneur), puis les entrées `bootstrap` de la configuration. Un nœud du réseau public n'a besoin de rien d'autre. Pour passer aussi par d'autres nœuds, indiquez-les :

   ```toml
   [dht]
   public_addr = ["203.0.113.7:4433"]
   bootstrap = ["<identifiant>@198.51.100.4:4433"]
   ```

   Demandez son identifiant et son adresse à l'opérateur d'un nœud en marche.

3. **Redémarrez le nœud et lisez le journal.** Il indique combien de pairs il a joints, puis la taille de sa table après s'être cherché lui-même :

   ```text
    INFO barking_node::dht::maintain: table: <n> peers reached at startup
    INFO barking_node::dht::maintain: table: <n> peers after the self lookup
   ```

   Sans `public_addr`, le journal affiche plutôt `[dht] without public_addr: table disabled, plain relay`.

4. **Publiez le nœud.** Donnez son identifiant et son adresse publique à vos contacts, ou à ceux qui utiliseront le relais. `barking-node init` a affiché l'identifiant ; `barking-node status` l'affiche à nouveau. Dans le client en ligne de commande, ils l'ajoutent avec `barking node add <ip:port> <identifiant>` : voir [Nœuds relais](../cli/nodes.md#ajouter-un-nœud).

## Ce que fait le nœud dans la table

- **Sa fiche.** Le nœud publie une fiche signée avec sa clé, qui porte ses adresses publiques, et la republie toutes les 24 heures. Clients et nœuds vérifient la signature et l'énigme d'identité avant de contacter l'adresse.
- **L'entretien.** Toutes les 10 minutes, il interroge les pairs dont il n'a plus de nouvelles et enregistre sa table dans `node.db` ; toutes les heures, il rafraîchit les parties de la table que personne n'a consultées. Un pair qui échoue 3 fois de suite sort de la table. La table limite aussi le nombre de nœuds qu'elle garde dans un même bloc d'adresses.
- **`status` et `peers`** montrent la table sans les adresses : voir [Exploiter](operate.md).

## Comment les paquets sont recopiés

<!-- figure: dht-replication -->

Pour chaque boîte aux lettres, les 5 nœuds dont l'identifiant est le plus proche de la clé de la boîte en sont responsables. Un client dépose chaque paquet sur 3 d'entre eux ; les nœuds responsables se recopient ensuite ce qui manque aux autres.

- **Rythme.** Une passe de copie complète toutes les heures. Quand un nœud entre parmi les 5 plus proches d'une boîte, cette boîte passe en premier, au plus tôt une minute plus tard.
- **Budget.** `replication_bytes_per_hour` plafonne ce que le nœud envoie, 512 Mio par heure par défaut ; un même nœud en reçoit au plus un cinquième. Une fois le plafond atteint, la passe s'arrête et reprend à la suivante.
- **Les mêmes règles qu'un dépôt.** Une copie passe les mêmes contrôles que le paquet d'un client (forme, expiration, quotas, preuve de travail à la difficulté de base). Une copie refusée est sautée, jamais réessayée en boucle.

`barking-node status` indique de combien de boîtes détenues le nœud est responsable, et combien d'octets il a envoyés dans la dernière heure. La ligne de journal périodique compte les passes.

## La carte du réseau

Une fois `[dht] public_addr` renseigné, le relais apparaît sur la [carte du réseau](https://www.nakocorp.com/en/network/) dans l'heure. La carte compte les nœuds par pays et par opérateur réseau, jamais par adresse. Elle vient de [`barking census`](../cli/census.md), qui parcourt la table à partir de quelques nœuds de départ et garde les nœuds qui ont répondu.

L'origine du nœud (système autonome et pays) figure aussi dans son bilan `Info` quand `[info] origin_lookup` est actif. Cette recherche envoie l'adresse du nœud au résolveur du système et à Team Cymru : voir [Configuration](configuration.md#origin_lookup).

## La liste de relais signée

Un nœud transmet aussi la liste signée de relais dont les clients se servent quand aucun des relais qu'ils connaissent ne répond. Il la télécharge en HTTPS toutes les heures, vérifie sa signature et la sert telle quelle. Le client la vérifie à nouveau : un nœud ne peut pas la modifier. Le nœud lui-même ne s'en sert pas pour rejoindre le réseau. Faire tourner un nœud ne vous met pas sur la liste : c'est son signataire qui choisit les relais.

Cette version ne fait encore confiance à aucun signataire : rien n'est téléchargé ni servi pour l'instant. Pour changer les adresses ou couper cette fonction, voir [Configuration](configuration.md#relay_lists).

## Ports et pare-feu

| Sens | Protocole et port | Pour quoi |
|---|---|---|
| Entrant | UDP 4433 (votre port `listen`) | Clients et autres nœuds, en QUIC. |
| Entrant | UDP 4434 | Le relais de push, si vous en faites tourner un (port de Compose). |
| Sortant | UDP, vers les ports des autres nœuds | Recherches, entretien et copies entre nœuds. |
| Sortant | UDP, vers les ports des relais de push | Réveils, et vérifications de `probe_relays`. |
| Sortant | DNS, par le résolveur du système | Noms des relais de push, et recherche d'origine. |
| Sortant | TCP 443, HTTPS | Le [bulletin de modération](configuration.md#moderation), et les listes de relais signées une fois que la version fait confiance à un signataire. |
| Sortant (relais de push) | TCP 443, HTTPS | Le service de notifications d'Apple. |

- **Connexion domestique.** Redirigez le port UDP du routeur vers la machine, et donnez à cette machine une adresse locale fixe.
- **IPv6.** Pas de redirection de port, mais le pare-feu de la machine ou de l'hébergeur bloque en général le trafic entrant : ouvrez aussi le port en IPv6, par exemple avec `ufw allow 4433/udp`, et dans l'interface de l'hébergeur.
- **Docker Desktop sur un Mac** masque au nœud l'adresse de ses pairs. Voir [Docker Compose](compose.md#héberger-sur-un-mac).
- **Aucune capacité n'est nécessaire.** Les deux ports sont au-dessus de 1024.

## Tester sur un réseau privé

Un nœud sur une adresse privée ou de bouclage ne fonctionne qu'avec `[dht] allow_private_addrs = true`, et les compilations release des clients le refusent. Ce réglage sert aux essais sur une seule machine ou sur un réseau fermé : voir [Tester avec un relais local](../cli/nodes.md#tester-avec-un-relais-local).

## Pour la suite

- [Exploiter](operate.md), pour surveiller le nœud une fois lancé.
- [Relais de push](push.md), pour les réveils des iPhone.
